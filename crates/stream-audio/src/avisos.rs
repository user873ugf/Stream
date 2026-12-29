//! Sons de aviso do app: alguém pediu para entrar, entrou, saiu...
//!
//! Tocam na caixa de som deste PC, por uma saída separada da transmissão, e nunca são mandados
//! aos outros. Os prontos são feitos aqui mesmo, por conta; a pessoa também pode escolher um
//! arquivo WAV, MP3 ou OGG curto, que é conferido e decodificado antes de aceitar.

use std::io::Cursor;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as ErroSymphonia;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

use crate::{CANAIS, Comum, TAXA, sistema, travar};

/// Um som pronto para tocar: 48 kHz, estéreo intercalado.
pub type Amostras = Arc<[f32]>;

/// Maior arquivo aceito.
pub const MAXIMO_BYTES: usize = 2 * 1024 * 1024;
/// Maior duração aceita.
pub const MAXIMO_SEGUNDOS: usize = 5;

/// Quanto a saída fica aberta depois do último som (abrir a caixa de som demora).
const OCIOSO: Duration = Duration::from_secs(3);
/// Sons ao mesmo tempo: além disso é barulho.
const MAXIMO_JUNTOS: usize = 4;

/// Sons prontos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Pronto {
    Sino,
    Toque,
    Harpa,
    Gota,
    Madeira,
    Suave,
    Digital,
}

#[derive(Clone, Copy)]
enum Onda {
    Seno,
    Triangulo,
    Quadrada,
}

/// Uma nota: onda, frequência no começo e no fim, atraso e duração em segundos.
struct Nota(Onda, f32, f32, f32, f32);

impl Pronto {
    pub const TODOS: [Pronto; 7] = [
        Pronto::Sino,
        Pronto::Toque,
        Pronto::Harpa,
        Pronto::Gota,
        Pronto::Madeira,
        Pronto::Suave,
        Pronto::Digital,
    ];

    /// Nome guardado nas configurações.
    pub fn id(self) -> &'static str {
        match self {
            Pronto::Sino => "sino",
            Pronto::Toque => "toque",
            Pronto::Harpa => "harpa",
            Pronto::Gota => "gota",
            Pronto::Madeira => "madeira",
            Pronto::Suave => "suave",
            Pronto::Digital => "digital",
        }
    }

    pub fn de_id(id: &str) -> Option<Self> {
        Self::TODOS.into_iter().find(|p| p.id() == id)
    }

    fn notas(self) -> Vec<Nota> {
        use Onda::*;
        let n = |onda, f, atraso, dura| Nota(onda, f, f, atraso, dura);
        match self {
            Pronto::Sino => vec![n(Seno, 880.0, 0.0, 1.1), n(Seno, 1760.0, 0.0, 0.6)],
            Pronto::Toque => vec![
                n(Triangulo, 660.0, 0.0, 0.18),
                n(Triangulo, 880.0, 0.16, 0.3),
            ],
            Pronto::Harpa => vec![
                n(Triangulo, 523.0, 0.0, 0.5),
                n(Triangulo, 659.0, 0.09, 0.5),
                n(Triangulo, 784.0, 0.18, 0.7),
            ],
            Pronto::Gota => vec![Nota(Seno, 1200.0, 500.0, 0.0, 0.16)],
            Pronto::Madeira => vec![
                Nota(Seno, 420.0, 260.0, 0.0, 0.1),
                Nota(Seno, 320.0, 200.0, 0.13, 0.12),
            ],
            Pronto::Suave => vec![n(Seno, 587.0, 0.0, 0.6), n(Seno, 440.0, 0.22, 0.9)],
            Pronto::Digital => vec![
                n(Quadrada, 988.0, 0.0, 0.09),
                n(Quadrada, 1319.0, 0.1, 0.16),
            ],
        }
    }

    pub fn amostras(self) -> Amostras {
        let taxa = TAXA as f32;
        let notas = self.notas();
        let total = notas.iter().fold(0.0f32, |m, n| m.max(n.3 + n.4));
        let mut mono = vec![0.0f32; (total * taxa) as usize + 1];
        for Nota(onda, f0, f1, atraso, dura) in notas {
            let inicio = (atraso * taxa) as usize;
            let n = (dura * taxa) as usize;
            let pico = if matches!(onda, Onda::Quadrada) {
                0.08
            } else {
                0.3
            };
            let mut fase = 0.0f32;
            for i in 0..n {
                let t = i as f32 / taxa;
                let parte = t / dura;
                fase = (fase + f0 * (f1 / f0).powf(parte) / taxa).fract();
                let x = match onda {
                    Onda::Seno => (fase * std::f32::consts::TAU).sin(),
                    Onda::Triangulo => 4.0 * (fase - 0.5).abs() - 1.0,
                    Onda::Quadrada => {
                        if fase < 0.5 {
                            1.0
                        } else {
                            -1.0
                        }
                    }
                };
                // Entra em 10 ms e some aos poucos, até um milésimo do volume.
                let volume = (t / 0.01).min(1.0) * 0.001f32.powf(parte);
                if let Some(saida) = mono.get_mut(inicio + i) {
                    *saida += x * pico * volume;
                }
            }
        }
        mono.into_iter().flat_map(|x| [x, x]).collect()
    }
}

/// Por que um arquivo não serve de aviso.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErroDoSom {
    /// Mais de [`MAXIMO_BYTES`].
    Grande,
    /// Mais de [`MAXIMO_SEGUNDOS`].
    Longo,
    /// Não é WAV, MP3 nem OGG, ou está estragado.
    Formato,
}

/// Lê um arquivo de som escolhido pela pessoa e o converte para 48 kHz estéreo.
pub fn ler_arquivo(dados: Vec<u8>) -> Result<Amostras, ErroDoSom> {
    if dados.len() > MAXIMO_BYTES {
        return Err(ErroDoSom::Grande);
    }
    let formato = |_: ErroSymphonia| ErroDoSom::Formato;
    let fonte = MediaSourceStream::new(Box::new(Cursor::new(dados)), Default::default());
    let mut leitor = symphonia::default::get_probe()
        .probe(
            &Hint::new(),
            fonte,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(formato)?;
    let trilha = leitor
        .default_track(TrackType::Audio)
        .ok_or(ErroDoSom::Formato)?;
    let id = trilha.id;
    let parametros = trilha
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or(ErroDoSom::Formato)?;
    let mut decodificador = symphonia::default::get_codecs()
        .make_audio_decoder(parametros, &AudioDecoderOptions::default())
        .map_err(formato)?;

    let mut taxa = 0u32;
    let mut som: Vec<f32> = Vec::new();
    let mut bloco: Vec<f32> = Vec::new();
    loop {
        let pacote = match leitor.next_packet() {
            Ok(Some(p)) if p.track_id == id => p,
            Ok(Some(_)) => continue,
            Ok(None) => break,
            // Alguns arquivos cortados terminam em erro: vale o que já saiu.
            Err(_) if !som.is_empty() => break,
            Err(_) => return Err(ErroDoSom::Formato),
        };
        let decodificado = match decodificador.decode(&pacote) {
            Ok(d) => d,
            Err(ErroSymphonia::DecodeError(_)) => continue,
            Err(_) => return Err(ErroDoSom::Formato),
        };
        let canais = decodificado.spec().channels().count();
        let esta_taxa = decodificado.spec().rate();
        if canais == 0
            || !(4_000..=384_000).contains(&esta_taxa)
            || (taxa != 0 && taxa != esta_taxa)
        {
            return Err(ErroDoSom::Formato);
        }
        taxa = esta_taxa;
        bloco.clear();
        decodificado.copy_to_vec_interleaved(&mut bloco);
        for quadro in bloco.chunks_exact(canais) {
            som.push(quadro[0]);
            som.push(if canais > 1 { quadro[1] } else { quadro[0] });
        }
        if som.len() / CANAIS > taxa as usize * MAXIMO_SEGUNDOS + taxa as usize / 10 {
            return Err(ErroDoSom::Longo);
        }
    }
    if som.is_empty() {
        return Err(ErroDoSom::Formato);
    }
    Ok(converter_taxa(&som, taxa))
}

/// Interpolação linear: basta para um aviso curto.
fn converter_taxa(som: &[f32], taxa: u32) -> Amostras {
    let limpar = |x: f32| {
        if x.is_finite() {
            x.clamp(-1.0, 1.0)
        } else {
            0.0
        }
    };
    let quadros = som.len() / CANAIS;
    let passo = f64::from(taxa) / f64::from(TAXA);
    let total = (quadros as f64 / passo) as usize;
    (0..total)
        .flat_map(|i| {
            let p = i as f64 * passo;
            let (a, f) = (p as usize, p.fract() as f32);
            let b = (a + 1).min(quadros - 1);
            [0, 1].map(|c| {
                let (x, y) = (limpar(som[a * CANAIS + c]), limpar(som[b * CANAIS + c]));
                x + (y - x) * f
            })
        })
        .collect()
}

struct Tocando {
    som: Amostras,
    posicao: usize,
    volume: f32,
}

/// Os sons que estão tocando agora numa saída de avisos.
pub(crate) struct Fila {
    lista: Mutex<Vec<Tocando>>,
    parada_desde: Mutex<Instant>,
}

impl Fila {
    /// Mistura os sons em `saida`. `false` quando a saída pode fechar.
    pub fn preencher(&self, saida: &mut [f32]) -> bool {
        saida.fill(0.0);
        let mut lista = travar(&self.lista);
        for t in lista.iter_mut() {
            let resto = &t.som[t.posicao..];
            for (s, x) in saida.iter_mut().zip(resto) {
                *s = (*s + x * t.volume).clamp(-1.0, 1.0);
            }
            t.posicao += resto.len().min(saida.len());
        }
        lista.retain(|t| t.posicao < t.som.len());
        let mut parada = travar(&self.parada_desde);
        if !lista.is_empty() {
            *parada = Instant::now();
        }
        parada.elapsed() < OCIOSO
    }
}

/// Toca os avisos. A caixa de som só fica aberta enquanto há o que tocar.
#[derive(Default)]
pub struct Avisador {
    saida: Mutex<Option<Arc<Comum>>>,
}

impl Avisador {
    /// Toca um som, com volume de 0 a 1, sem esperar.
    pub fn tocar(&self, som: &Amostras, volume: f32) {
        let novo = Tocando {
            som: Arc::clone(som),
            posicao: 0,
            volume: volume.clamp(0.0, 1.0),
        };
        let mut saida = travar(&self.saida);
        if let Some(comum) = saida.as_ref()
            && let Some(fila) = &comum.avisos
        {
            let mut lista = travar(&fila.lista);
            if !comum.parar.load(Ordering::Relaxed) {
                if lista.len() < MAXIMO_JUNTOS {
                    lista.push(novo);
                }
                return;
            }
        }
        let comum = Arc::new(Comum {
            avisos: Some(Fila {
                lista: Mutex::new(vec![novo]),
                parada_desde: Mutex::new(Instant::now()),
            }),
            ..Comum::novo()
        });
        let c = Arc::clone(&comum);
        let abriu = thread::Builder::new()
            .name("avisos".into())
            .spawn(move || sistema::tocar(&c));
        *saida = abriu.is_ok().then_some(comum);
    }

    /// Para tudo o que estiver tocando.
    pub fn calar(&self) {
        if let Some(comum) = travar(&self.saida).take() {
            comum.parar.store(true, Ordering::Relaxed);
        }
    }
}

impl Drop for Avisador {
    fn drop(&mut self) {
        self.calar();
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn wav(taxa: u32, canais: u16, segundos: f32) -> Vec<u8> {
        let quadros = (taxa as f32 * segundos) as u32;
        let bytes = quadros * u32::from(canais) * 2;
        let mut w = Vec::new();
        w.extend(b"RIFF");
        w.extend((36 + bytes).to_le_bytes());
        w.extend(b"WAVEfmt ");
        w.extend(16u32.to_le_bytes());
        w.extend(1u16.to_le_bytes());
        w.extend(canais.to_le_bytes());
        w.extend(taxa.to_le_bytes());
        w.extend((taxa * u32::from(canais) * 2).to_le_bytes());
        w.extend((canais * 2).to_le_bytes());
        w.extend(16u16.to_le_bytes());
        w.extend(b"data");
        w.extend(bytes.to_le_bytes());
        for i in 0..quadros {
            let x =
                ((i as f32 * 440.0 / taxa as f32 * std::f32::consts::TAU).sin() * 16_000.0) as i16;
            for _ in 0..canais {
                w.extend(x.to_le_bytes());
            }
        }
        w
    }

    #[test]
    fn prontos_tem_som_e_nao_estouram() {
        for p in Pronto::TODOS {
            let som = p.amostras();
            let pico = som.iter().fold(0.0f32, |m, x| m.max(x.abs()));
            assert!((0.05..=1.0).contains(&pico), "{p:?}: {pico}");
            assert!(som.len() / CANAIS < TAXA as usize * 2);
            assert_eq!(Pronto::de_id(p.id()), Some(p));
        }
    }

    #[test]
    fn le_wav_e_converte_a_taxa() {
        let som = ler_arquivo(wav(44_100, 1, 1.0)).unwrap();
        let segundos = som.len() as f32 / CANAIS as f32 / TAXA as f32;
        assert!((segundos - 1.0).abs() < 0.01, "{segundos}");
        assert!(som.iter().any(|x| x.abs() > 0.3));
    }

    #[test]
    fn recusa_o_que_nao_serve() {
        assert_eq!(
            ler_arquivo(vec![0; MAXIMO_BYTES + 1]),
            Err(ErroDoSom::Grande)
        );
        assert_eq!(ler_arquivo(wav(8_000, 1, 7.0)), Err(ErroDoSom::Longo));
        assert_eq!(ler_arquivo(Vec::new()), Err(ErroDoSom::Formato));
        assert_eq!(
            ler_arquivo(b"isto nao e som".repeat(100)),
            Err(ErroDoSom::Formato)
        );
        // Cabeçalho certo com o resto estragado: erro ou silêncio, nunca uma queda.
        let mut estragado = wav(48_000, 2, 0.2);
        for (i, b) in estragado.iter_mut().enumerate().skip(12) {
            *b = b.wrapping_mul(31).wrapping_add(i as u8);
        }
        let _ = ler_arquivo(estragado);
    }

    #[test]
    fn mistura_e_avisa_quando_acabou() {
        let som: Amostras = vec![0.4; 200].into();
        let tocando = |volume| Tocando {
            som: Arc::clone(&som),
            posicao: 0,
            volume,
        };
        let fila = Fila {
            lista: Mutex::new(vec![tocando(1.0), tocando(0.5)]),
            parada_desde: Mutex::new(Instant::now()),
        };
        let mut saida = [0.0; 150];
        assert!(fila.preencher(&mut saida));
        assert!((saida[0] - 0.6).abs() < 1e-6);
        fila.preencher(&mut saida);
        assert!(saida[49] > 0.5 && saida[50] == 0.0);
        assert!(travar(&fila.lista).is_empty());
        *travar(&fila.parada_desde) = Instant::now() - OCIOSO;
        assert!(!fila.preencher(&mut saida));
    }
}
