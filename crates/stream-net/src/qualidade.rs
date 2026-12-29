//! Qualidade automática e resolução por pessoa.
//!
//! Como a transmissão vai direto de PC para PC, quem transmite codifica uma **versão** do vídeo
//! para cada par (codec, resolução) em uso. Codificar custa placa de vídeo, então há no máximo
//! [`MAX_VERSOES`] ao mesmo tempo. O [`Regente`] decide, a partir da banda medida de cada
//! pessoa (GCC, do WebRTC) e da resolução que ela pediu:
//!
//! 1. que versões existem e quem recebe qual;
//! 2. a taxa de bits de cada versão (cai na hora, sobe devagar);
//! 3. quando descer um degrau de resolução e, no fim, de 60 para 30 quadros por segundo.
//!
//! É só conta: não abre nada nem sabe o que é uma placa de vídeo.

use std::time::{Duration, Instant};

use stream_core::{CodecDeVideo, Resolucao, bitrate_para};
pub use stream_core::{Versao, VersaoEmUso};

/// Versões do vídeo codificadas ao mesmo tempo.
pub const MAX_VERSOES: usize = 2;

/// Parte da banda medida que o vídeo pode usar: sobra para o som, os reenvios e a folga.
const PARTE_DO_VIDEO: f64 = 0.85;
/// Abaixo desta fração da taxa ideal, a imagem fica melhor numa resolução menor.
const FRACAO_PARA_DESCER: f64 = 0.45;
/// Para subir um degrau, a banda precisa cobrir esta fração da taxa ideal dele.
const FRACAO_PARA_SUBIR: f64 = 0.75;
const TEMPO_PARA_DESCER: Duration = Duration::from_secs(3);
const TEMPO_PARA_SUBIR: Duration = Duration::from_secs(12);
/// Quanto a taxa pode subir por segundo.
const SUBIDA_POR_SEGUNDO: f64 = 1.08;
/// Taxa mais baixa pedida ao encoder.
const BITRATE_MINIMO: u32 = 500_000;

/// O que se sabe de uma pessoa assistindo.
#[derive(Debug, Clone)]
pub struct Demanda {
    pub id: u64,
    /// Codecs que os dois lados têm, do melhor para o pior.
    pub codecs: Vec<CodecDeVideo>,
    /// Resolução escolhida (`None` = automático).
    pub pedida: Option<Resolucao>,
    /// Banda medida, em bits por segundo (`None` = ainda sem medida).
    pub banda: Option<u64>,
}

/// O que uma pessoa recebe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entrega {
    pub id: u64,
    pub versao: Versao,
    /// A pessoa pediu outra resolução, mas as versões já estavam todas em uso.
    pub limitada: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plano {
    pub versoes: Vec<VersaoEmUso>,
    pub entregas: Vec<Entrega>,
}

/// Taxa ideal de uma resolução.
fn ideal(resolucao: Resolucao, fps: u32) -> f64 {
    let (l, a) = resolucao.caixa();
    f64::from(bitrate_para(l, a, fps))
}

/// O degrau automático de uma pessoa.
struct Degrau {
    id: u64,
    resolucao: Resolucao,
    lento: bool,
    apertado_desde: Option<Instant>,
    folgado_desde: Option<Instant>,
}

/// Guarda o que é preciso lembrar entre uma conta e outra.
#[derive(Default)]
pub struct Regente {
    degraus: Vec<Degrau>,
    /// Taxa de cada versão e quem a recebia.
    taxas: Vec<(Versao, f64, Vec<u64>)>,
    ultima: Option<Instant>,
}

impl Regente {
    /// Refaz o plano. `maximo` e `fps` são a escolha de quem transmite.
    pub fn planejar(
        &mut self,
        agora: Instant,
        demandas: &[Demanda],
        maximo: Resolucao,
        fps: u32,
    ) -> Plano {
        let passou = self
            .ultima
            .map_or(0.0, |t| agora.saturating_duration_since(t).as_secs_f64());
        self.ultima = Some(agora);
        self.degraus
            .retain(|d| demandas.iter().any(|p| p.id == d.id));

        let desejos: Vec<Resolucao> = demandas
            .iter()
            .map(|p| self.desejo(agora, p, maximo, fps))
            .collect();
        let entregas = distribuir(demandas, &desejos);

        let mut versoes: Vec<VersaoEmUso> = Vec::new();
        for e in &entregas {
            if versoes.iter().any(|v| v.versao == e.versao) {
                continue;
            }
            let quem = || {
                entregas
                    .iter()
                    .zip(demandas)
                    .filter(|(outra, _)| outra.versao == e.versao)
                    .map(|(_, p)| p)
            };
            // A versão roda a 30 quadros só se todos os que a recebem estiverem no fim da linha.
            let lenta =
                fps > 30 && quem().all(|p| self.degraus.iter().any(|d| d.id == p.id && d.lento));
            let fps = if lenta { 30 } else { fps };
            let teto = ideal(e.versao.resolucao, fps);
            let banda = quem()
                .filter_map(|p| p.banda)
                .min()
                .map_or(teto, |b| b as f64 * PARTE_DO_VIDEO);
            let alvo = banda.clamp(f64::from(BITRATE_MINIMO).min(teto), teto);
            // Sobe devagar, para não derrubar a rede de quem já estava apertado. Mas se quem
            // segurava a taxa foi para outra versão, os que ficaram não têm por que esperar.
            let mesma_gente = |antes: &[u64]| antes.iter().all(|id| quem().any(|p| p.id == *id));
            let taxa = match self.taxas.iter().find(|(v, ..)| *v == e.versao) {
                Some((_, antes, gente)) if alvo > *antes && mesma_gente(gente) => {
                    alvo.min(antes * SUBIDA_POR_SEGUNDO.powf(passou))
                }
                _ => alvo,
            };
            versoes.push(VersaoEmUso {
                versao: e.versao,
                bitrate: taxa as u32,
                quadros_por_segundo: fps,
            });
        }
        self.taxas = versoes
            .iter()
            .map(|v| {
                let gente = entregas.iter().filter(|e| e.versao == v.versao);
                (
                    v.versao,
                    f64::from(v.bitrate),
                    gente.map(|e| e.id).collect(),
                )
            })
            .collect();
        Plano { versoes, entregas }
    }

    /// Resolução que a pessoa deveria receber agora.
    fn desejo(&mut self, agora: Instant, p: &Demanda, maximo: Resolucao, fps: u32) -> Resolucao {
        let i = match self.degraus.iter().position(|d| d.id == p.id) {
            Some(i) => i,
            None => {
                self.degraus.push(Degrau {
                    id: p.id,
                    resolucao: maximo,
                    lento: false,
                    apertado_desde: None,
                    folgado_desde: None,
                });
                self.degraus.len() - 1
            }
        };
        let d = &mut self.degraus[i];
        if let Some(pedida) = p.pedida {
            // Escolha manual: a resolução fica; só a taxa de bits acompanha a rede.
            d.resolucao = pedida.min(maximo);
            d.lento = false;
            d.apertado_desde = None;
            d.folgado_desde = None;
            return d.resolucao;
        }
        d.resolucao = d.resolucao.min(maximo);
        let Some(banda) = p.banda.map(|b| b as f64 * PARTE_DO_VIDEO) else {
            return d.resolucao;
        };

        let apertado = banda < ideal(d.resolucao, fps) * FRACAO_PARA_DESCER;
        let seguinte = if d.lento {
            Some(d.resolucao)
        } else {
            d.resolucao.maior().filter(|r| *r <= maximo)
        };
        let folgado = seguinte.is_some_and(|r| banda > ideal(r, fps) * FRACAO_PARA_SUBIR);

        let passou = |desde: &mut Option<Instant>, vale: bool, tempo: Duration| {
            if !vale {
                *desde = None;
                return false;
            }
            let inicio = *desde.get_or_insert(agora);
            let pronto = agora.saturating_duration_since(inicio) >= tempo;
            if pronto {
                *desde = None;
            }
            pronto
        };
        if passou(&mut d.apertado_desde, apertado, TEMPO_PARA_DESCER) {
            match d.resolucao.menor() {
                Some(menor) => d.resolucao = menor,
                None => d.lento = true,
            }
        } else if passou(&mut d.folgado_desde, folgado, TEMPO_PARA_SUBIR) {
            if d.lento {
                d.lento = false;
            } else if let Some(r) = seguinte {
                d.resolucao = r;
            }
        }
        d.resolucao
    }
}

/// Escolhe no máximo [`MAX_VERSOES`] versões e quem recebe qual. Ninguém recebe mais linhas do
/// que pediu; se faltar versão, recebe a mais próxima abaixo.
fn distribuir(demandas: &[Demanda], desejos: &[Resolucao]) -> Vec<Entrega> {
    let mut candidatas: Vec<Versao> = Vec::new();
    for p in demandas {
        for &codec in &p.codecs {
            for &resolucao in desejos {
                let v = Versao { codec, resolucao };
                if !candidatas.contains(&v) {
                    candidatas.push(v);
                }
            }
        }
    }
    candidatas.sort();

    // Custo de atender uma pessoa com uma versão (`None` = não serve).
    let custo = |p: &Demanda, desejo: Resolucao, v: &Versao| -> Option<u32> {
        let codec = p.codecs.iter().position(|c| *c == v.codec)? as u32;
        (v.resolucao <= desejo).then(|| {
            let degraus = Resolucao::TODAS
                .iter()
                .filter(|r| **r > v.resolucao && **r <= desejo)
                .count() as u32;
            degraus * 20 + codec * 2
        })
    };
    let avaliar = |conjunto: &[Versao]| -> Option<(u32, Vec<Versao>)> {
        // Uma versão a mais custa placa de vídeo: só vale se melhorar a imagem de alguém.
        let mut total = conjunto.len() as u32;
        let mut escolhas = Vec::with_capacity(demandas.len());
        for (p, &desejo) in demandas.iter().zip(desejos) {
            let (c, v) = conjunto
                .iter()
                .filter_map(|v| Some((custo(p, desejo, v)?, *v)))
                .min()?;
            total += c;
            escolhas.push(v);
        }
        Some((total, escolhas))
    };

    let mut melhor: Option<(u32, Vec<Versao>)> = None;
    // Passa do limite só se não houver nenhum jeito de atender todo mundo com menos.
    for tamanho in 1..=demandas.len() {
        if tamanho > MAX_VERSOES && melhor.is_some() {
            break;
        }
        combinar(&candidatas, tamanho, &mut Vec::new(), 0, &mut |conjunto| {
            if let Some(novo) = avaliar(conjunto)
                && melhor.as_ref().is_none_or(|(c, _)| novo.0 < *c)
            {
                melhor = Some(novo);
            }
        });
    }
    let Some((_, escolhas)) = melhor else {
        return Vec::new();
    };
    demandas
        .iter()
        .zip(desejos)
        .zip(escolhas)
        .map(|((p, &desejo), versao)| Entrega {
            id: p.id,
            versao,
            limitada: versao.resolucao != desejo,
        })
        .collect()
}

fn combinar(
    todas: &[Versao],
    tamanho: usize,
    atual: &mut Vec<Versao>,
    inicio: usize,
    f: &mut dyn FnMut(&[Versao]),
) {
    if atual.len() == tamanho {
        f(atual);
        return;
    }
    for i in inicio..todas.len() {
        atual.push(todas[i]);
        combinar(todas, tamanho, atual, i + 1, f);
        atual.pop();
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use CodecDeVideo::*;
    use Resolucao::*;

    fn pessoa(id: u64, codecs: &[CodecDeVideo], pedida: Option<Resolucao>) -> Demanda {
        Demanda {
            id,
            codecs: codecs.to_vec(),
            pedida,
            banda: None,
        }
    }

    #[test]
    fn uma_versao_por_pessoa_ate_o_limite() {
        let mut r = Regente::default();
        let gente = [
            pessoa(1, &[H265, H264], None),
            pessoa(2, &[H264], None),
            pessoa(3, &[Av1, H264], None),
        ];
        let plano = r.planejar(Instant::now(), &gente, P1080, 60);
        assert!(plano.versoes.len() <= MAX_VERSOES);
        assert_eq!(plano.entregas.len(), 3);
        // Quem só tem H.264 recebe H.264.
        assert_eq!(plano.entregas[1].versao.codec, H264);
        assert!(plano.entregas.iter().all(|e| !e.limitada));
    }

    #[test]
    fn terceira_resolucao_cai_na_mais_proxima_abaixo() {
        let gente = [
            pessoa(1, &[H264], Some(P1080)),
            pessoa(2, &[H264], Some(P720)),
            pessoa(3, &[H264], Some(P480)),
        ];
        let plano = Regente::default().planejar(Instant::now(), &gente, P1080, 60);
        assert_eq!(plano.versoes.len(), 2);
        for (e, p) in plano.entregas.iter().zip(&gente) {
            assert!(e.versao.resolucao <= p.pedida.unwrap(), "nunca acima");
        }
        assert_eq!(plano.entregas.iter().filter(|e| e.limitada).count(), 1);
    }

    #[test]
    fn maximo_de_quem_transmite_vale_para_todos() {
        let gente = [pessoa(1, &[H264], Some(P1440))];
        let plano = Regente::default().planejar(Instant::now(), &gente, P720, 60);
        assert_eq!(plano.entregas[0].versao.resolucao, P720);
        assert!(!plano.entregas[0].limitada);
    }

    #[test]
    fn rede_fraca_baixa_taxa_depois_resolucao_depois_quadros() {
        let mut r = Regente::default();
        let t0 = Instant::now();
        let mut p = pessoa(1, &[H264], None);
        let plano = r.planejar(t0, std::slice::from_ref(&p), P1080, 60);
        assert_eq!(plano.versoes[0].bitrate, 8_709_120);

        // Caiu para 6 Mb/s: só a taxa muda, e na hora.
        p.banda = Some(6_000_000);
        let plano = r.planejar(
            t0 + Duration::from_millis(500),
            std::slice::from_ref(&p),
            P1080,
            60,
        );
        assert_eq!(plano.versoes[0].versao.resolucao, P1080);
        assert_eq!(plano.versoes[0].bitrate, 5_100_000);

        // Muito fraca por um bom tempo: 480p a 30 quadros.
        p.banda = Some(700_000);
        let mut ultimo = Plano::default();
        for i in 1..60 {
            ultimo = r.planejar(
                t0 + Duration::from_millis(500 + i * 500),
                std::slice::from_ref(&p),
                P1080,
                60,
            );
        }
        assert_eq!(ultimo.versoes[0].versao.resolucao, P480);
        assert_eq!(ultimo.versoes[0].quadros_por_segundo, 30);

        // A rede volta: sobe degrau por degrau, sem pular.
        p.banda = Some(50_000_000);
        let mut vistas = Vec::new();
        for i in 0..200 {
            let plano = r.planejar(
                t0 + Duration::from_secs(40) + Duration::from_millis(i * 500),
                std::slice::from_ref(&p),
                P1080,
                60,
            );
            let v = plano.versoes[0].versao.resolucao;
            if vistas.last() != Some(&v) {
                vistas.push(v);
            }
        }
        assert_eq!(vistas, vec![P480, P720, P1080]);
    }

    #[test]
    fn pessoa_com_rede_fraca_nao_piora_a_dos_outros() {
        let mut r = Regente::default();
        let t0 = Instant::now();
        let mut boa = pessoa(1, &[H264], None);
        boa.banda = Some(40_000_000);
        let mut fraca = pessoa(2, &[H264], None);
        fraca.banda = Some(1_500_000);
        let gente = [boa, fraca];
        let mut plano = Plano::default();
        for i in 0..40 {
            plano = r.planejar(t0 + Duration::from_millis(i * 500), &gente, P1080, 60);
        }
        let versao = |id| {
            let e = plano.entregas.iter().find(|e| e.id == id).unwrap();
            *plano.versoes.iter().find(|v| v.versao == e.versao).unwrap()
        };
        assert_eq!(versao(1).versao.resolucao, P1080);
        assert!(versao(1).bitrate > 5_000_000);
        assert!(versao(2).versao.resolucao < P1080);
        assert!(versao(2).bitrate < 1_500_000);
    }
}
