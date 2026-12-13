//! Sincronia do som com a imagem em quem assiste.
//!
//! Quem transmite marca o vídeo e o som com o mesmo relógio (o contador de alta precisão do
//! PC dele). Aqui, cada chegada diz quanto tempo depois do momento marcado ela aconteceu no
//! relógio deste PC (o "atraso", que inclui a diferença entre os dois relógios). O som é tocado
//! com um atraso fixo escolhido para:
//!
//! - nunca tocar um pacote antes de ele chegar (atraso dos pacotes de som mais lentos + folga);
//! - sair junto com a imagem, que aparece ao chegar e ser decodificada (atraso médio do vídeo +
//!   tempo de decodificar e desenhar).
//!
//! Como só o som espera, se a imagem chegar antes do som (raro: o vídeo passa por mais etapas)
//! ela fica um pouco adiantada.

use std::collections::VecDeque;
use std::time::Instant;

use crate::CANAIS;

/// Tempo entre o quadro chegar e aparecer na tela (decodificar, converter, desenhar).
const DECODIFICAR_E_MOSTRAR_100NS: i64 = 300_000;

/// Folga acima do atraso dos pacotes de som mais lentos (variação da rede).
const FOLGA_DO_SOM_100NS: i64 = 300_000;

/// Quanto o atraso dos pacotes mais lentos é esquecido por segundo (a rede melhorou).
const ESQUECER_POR_SEGUNDO_100NS: f64 = 20_000.0;

/// Peso de cada quadro novo na média do atraso do vídeo.
const PESO_DO_VIDEO: f64 = 0.05;

/// O som espera o vídeo no máximo isto além do necessário para ele mesmo.
const ESPERA_MAXIMA_100NS: i64 = 10_000_000;

/// Sem vídeo por este tempo (imagem parada), o som deixa de esperar por ele.
const VIDEO_RECENTE_100NS: i64 = 20_000_000;

/// Relógio que diz qual momento do som deve estar saindo na caixa de som agora.
pub struct Sincronia {
    zero: Instant,
    /// Média do atraso dos quadros de vídeo.
    video: Option<f64>,
    video_visto: i64,
    /// Atraso dos pacotes de som mais lentos (sobe na hora, desce devagar).
    som: Option<f64>,
    som_visto: i64,
}

impl Sincronia {
    pub fn nova(zero: Instant) -> Self {
        Self {
            zero,
            video: None,
            video_visto: 0,
            som: None,
            som_visto: 0,
        }
    }

    /// Momento no relógio deste PC, em unidades de 100 ns desde `zero`.
    fn local(&self, momento: Instant) -> i64 {
        (momento.saturating_duration_since(self.zero).as_nanos() / 100) as i64
    }

    pub fn video_chegou(&mut self, tempo_100ns: i64, chegada: Instant) {
        let agora = self.local(chegada);
        let atraso = (agora - tempo_100ns) as f64;
        self.video = Some(match self.video {
            Some(media) => media + PESO_DO_VIDEO * (atraso - media),
            None => atraso,
        });
        self.video_visto = agora;
    }

    pub fn som_chegou(&mut self, tempo_100ns: i64, chegada: Instant) {
        let agora = self.local(chegada);
        let atraso = (agora - tempo_100ns) as f64;
        self.som = Some(match self.som {
            Some(lento) => {
                let passou = (agora - self.som_visto).max(0) as f64 / 10_000_000.0;
                atraso.max(lento - ESQUECER_POR_SEGUNDO_100NS * passou)
            }
            None => atraso,
        });
        self.som_visto = agora;
    }

    /// Atraso com que o som é tocado (100 ns), ou `None` antes do primeiro pacote de som.
    pub fn atraso(&self, momento: Instant) -> Option<i64> {
        let do_som = self.som? as i64 + FOLGA_DO_SOM_100NS;
        let mut atraso = do_som;
        if let Some(video) = self.video
            && self.local(momento) - self.video_visto < VIDEO_RECENTE_100NS
        {
            let do_video = video as i64 + DECODIFICAR_E_MOSTRAR_100NS;
            atraso = atraso.max(do_video.min(do_som + ESPERA_MAXIMA_100NS));
        }
        Some(atraso)
    }

    /// Quanto o som espera depois de chegar (ms), contado a partir dos pacotes mais lentos.
    /// (O atraso em si inclui a diferença entre os relógios dos dois PCs, que não dá para
    /// separar da rede; esta diferença não.)
    pub fn espera_ms(&self, momento: Instant) -> Option<f64> {
        let atraso = self.atraso(momento)?;
        Some((atraso - self.som? as i64) as f64 / 10_000.0)
    }

    /// Momento do som (no relógio de quem transmite) que deve ser ouvido em `momento`.
    pub fn tempo_do_som(&self, momento: Instant) -> Option<i64> {
        Some(self.local(momento) - self.atraso(momento)?)
    }
}

/// Número da amostra (48 kHz) de um momento em unidades de 100 ns.
pub fn amostra_de(tempo_100ns: i64) -> i64 {
    (i128::from(tempo_100ns) * 6).div_euclid(1250) as i64
}

/// Diferença entre o que sai e o que deveria sair a partir da qual o som é acelerado ou
/// atrasado de leve (10 ms).
const DESVIO_TOLERADO: i64 = 480;

/// Diferença a partir da qual o som pula direto para o lugar certo (100 ms).
const DESVIO_DE_SALTO: i64 = 4_800;

/// Na correção leve, uma amostra a mais ou a menos a cada tantas (0,5 %: imperceptível).
const PASSO_DA_CORRECAO: u32 = 200;

/// No máximo 3 s de som guardados.
const MAXIMO_GUARDADO: usize = 3 * 48_000;

struct Bloco {
    /// Número da primeira amostra.
    inicio: i64,
    /// Amostras intercaladas (E, D, E, D...).
    pcm: Vec<f32>,
}

impl Bloco {
    fn fim(&self) -> i64 {
        self.inicio + (self.pcm.len() / CANAIS) as i64
    }
}

/// Som decodificado esperando a hora de tocar, em ordem de tempo.
#[derive(Default)]
pub struct Fila {
    blocos: VecDeque<Bloco>,
    /// Próxima amostra a sair.
    cursor: Option<i64>,
    contador: u32,
}

impl Fila {
    /// Guarda um bloco que começa na amostra `inicio`. Blocos que chegaram tarde demais (já
    /// passou a hora deles) ou repetidos são descartados.
    pub fn inserir(&mut self, inicio: i64, pcm: Vec<f32>) {
        let bloco = Bloco { inicio, pcm };
        if self.cursor.is_some_and(|c| bloco.fim() <= c) || bloco.pcm.is_empty() {
            return;
        }
        let posicao = self.blocos.partition_point(|b| b.inicio < inicio);
        if self.blocos.get(posicao).is_some_and(|b| b.inicio == inicio) {
            return;
        }
        self.blocos.insert(posicao, bloco);
        let mut guardado: usize = self.blocos.iter().map(|b| b.pcm.len() / CANAIS).sum();
        while guardado > MAXIMO_GUARDADO {
            let Some(b) = self.blocos.pop_front() else {
                break;
            };
            guardado -= b.pcm.len() / CANAIS;
        }
    }

    /// Preenche `saida` (intercalada) com o som que deve ser ouvido a partir da amostra `alvo`
    /// (`None`: ainda não se sabe; sai silêncio). Devolve quantas amostras tinham som.
    pub fn ler(&mut self, saida: &mut [f32], alvo: Option<i64>) -> usize {
        let Some(alvo) = alvo else {
            saida.fill(0.0);
            self.cursor = None;
            return 0;
        };
        let mut cursor = self.cursor.unwrap_or(alvo);
        if (cursor - alvo).abs() > DESVIO_DE_SALTO {
            cursor = alvo;
        }
        let desvio = cursor - alvo;
        // Adiantado: repete uma amostra de vez em quando; atrasado: pula uma.
        let correcao = if desvio > DESVIO_TOLERADO {
            -1
        } else if desvio < -DESVIO_TOLERADO {
            1
        } else {
            0
        };
        let mut com_som = 0;
        for quadro in saida.as_chunks_mut::<CANAIS>().0 {
            while self.blocos.front().is_some_and(|b| b.fim() <= cursor) {
                self.blocos.pop_front();
            }
            match self.blocos.front() {
                Some(b) if b.inicio <= cursor => {
                    let i = (cursor - b.inicio) as usize * CANAIS;
                    quadro.copy_from_slice(&b.pcm[i..i + CANAIS]);
                    com_som += 1;
                }
                _ => quadro.fill(0.0),
            }
            self.contador = self.contador.wrapping_add(1);
            let passo = if correcao != 0 && self.contador.is_multiple_of(PASSO_DA_CORRECAO) {
                1 + correcao
            } else {
                1
            };
            cursor += passo;
        }
        self.cursor = Some(cursor);
        com_som
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use std::time::Duration;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn amostras_de_pacotes_seguidos_sao_exatas() {
        let base = 987_654_321;
        for k in 0..100 {
            assert_eq!(amostra_de(base + k * 200_000) - amostra_de(base), 960 * k);
        }
    }

    #[test]
    fn som_espera_o_video_mais_lento() {
        let zero = Instant::now();
        let mut s = Sincronia::nova(zero);
        // Relógio de quem transmite 5 s "à frente"; som chega 20 ms depois, vídeo 80 ms.
        let diferenca = -50_000_000;
        for n in 0..50u64 {
            let t = (n * 20) as i64 * 10_000;
            s.som_chegou(t + diferenca, zero + ms(n * 20 + 20));
            s.video_chegou(t + diferenca, zero + ms(n * 20 + 80));
        }
        let agora = zero + ms(1000);
        let atraso = s.atraso(agora).unwrap() + diferenca;
        // 80 ms do vídeo + 30 ms para decodificar e mostrar.
        assert!((atraso - 1_100_000).abs() < 20_000, "atraso {atraso}");
    }

    #[test]
    fn sem_video_o_som_so_espera_a_rede() {
        let zero = Instant::now();
        let mut s = Sincronia::nova(zero);
        s.som_chegou(0, zero + ms(20));
        s.som_chegou(200_000, zero + ms(60)); // um pacote 20 ms mais lento
        s.som_chegou(400_000, zero + ms(60));
        assert_eq!(s.atraso(zero + ms(100)), Some(400_000 + FOLGA_DO_SOM_100NS));
        // Vídeo antigo (imagem parada) não segura o som.
        s.video_chegou(0, zero + ms(500));
        assert_eq!(
            s.atraso(zero + ms(4000)),
            Some(400_000 + FOLGA_DO_SOM_100NS)
        );
    }

    fn bloco(valor: f32, amostras: usize) -> Vec<f32> {
        vec![valor; amostras * CANAIS]
    }

    #[test]
    fn fila_toca_na_ordem_e_silencio_no_buraco() {
        let mut f = Fila::default();
        f.inserir(960 * 2, bloco(0.3, 960));
        f.inserir(0, bloco(0.1, 960));
        let mut saida = vec![1.0; 960 * 3 * CANAIS];
        let com_som = f.ler(&mut saida, Some(0));
        assert_eq!(com_som, 960 * 2);
        assert_eq!(saida[0], 0.1);
        assert_eq!(saida[960 * CANAIS], 0.0);
        assert_eq!(saida[960 * 2 * CANAIS], 0.3);
        // Chegou tarde: já passou.
        let antes = f.blocos.len();
        f.inserir(960, bloco(0.2, 960));
        assert_eq!(f.blocos.len(), antes);
    }

    #[test]
    fn fila_pula_quando_fica_muito_atrasada_e_corrige_de_leve() {
        let mut f = Fila::default();
        f.inserir(0, bloco(0.5, 48_000));
        let mut saida = vec![0.0; 480 * CANAIS];
        f.ler(&mut saida, Some(0));
        assert_eq!(f.cursor, Some(480));
        // Alvo 200 ms à frente: salta.
        f.ler(&mut saida, Some(480 + 9_600));
        assert_eq!(f.cursor, Some(480 + 9_600 + 480));
        // Alvo 20 ms à frente: acelera 1 amostra a cada 200.
        let antes = f.cursor.unwrap();
        let mut saida = vec![0.0; 2_000 * CANAIS];
        f.ler(&mut saida, Some(antes + 960));
        assert_eq!(f.cursor, Some(antes + 2_000 + 10));
    }
}
