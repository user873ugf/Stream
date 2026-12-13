//! Caixa de som no Linux e no macOS com o `cpal` (ALSA, que no Linux passa pelo PipeWire ou
//! PulseAudio; CoreAudio no Mac).
//!
//! O `cpal` chama a função de preencher na thread de áudio dele, informando quando aquele
//! trecho vai sair da caixa: é o mesmo modelo do WASAPI no Windows, então a sincronia com o vídeo
//! (`Comum::preencher`) funciona igual. Se a saída não aceitar 48 kHz, o som é convertido para a
//! taxa dela (interpolação linear) e os canais a mais recebem silêncio.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use crate::{CANAIS, Comum, TAXA};

/// Toca até `comum.parar`. Se a caixa de som cair (fone desconectado), abre de novo.
pub fn tocar(comum: &Arc<Comum>) {
    while !comum.parar.load(Ordering::Relaxed) {
        match abrir(comum) {
            Ok((stream, caiu)) => {
                comum.definir_erro(None);
                while !comum.parar.load(Ordering::Relaxed)
                    && !*caiu.lock().unwrap_or_else(|e| e.into_inner())
                {
                    std::thread::sleep(Duration::from_millis(100));
                }
                drop(stream);
            }
            Err(e) => {
                comum.definir_erro(Some(e));
                // Sem caixa de som: o som segue o caminho (fila, sincronia) e é descartado.
                let mut pcm = vec![0.0; 960 * CANAIS];
                let fim = Instant::now() + Duration::from_secs(2);
                while Instant::now() < fim && !comum.parar.load(Ordering::Relaxed) {
                    comum.preencher(&mut pcm, Instant::now());
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
    }
}

type Aberto = (cpal::Stream, Arc<Mutex<bool>>);

fn abrir(comum: &Arc<Comum>) -> Result<Aberto, String> {
    let host = cpal::default_host();
    let saida = host
        .default_output_device()
        .ok_or("nenhuma caixa de som encontrada")?;
    let padrao = saida
        .default_output_config()
        .map_err(|e| format!("a caixa de som não informou o formato: {e}"))?;
    // 48 kHz em f32 se a saída aceitar; senão, a taxa e os canais dela.
    let aceita_48k = saida.supported_output_configs().is_ok_and(|mut lista| {
        lista.any(|c| {
            c.sample_format() == cpal::SampleFormat::F32
                && c.channels() >= 2
                && c.min_sample_rate() <= TAXA
                && c.max_sample_rate() >= TAXA
        })
    });
    let (canais, taxa) = if aceita_48k {
        (2, TAXA)
    } else {
        (padrao.channels().max(1), padrao.sample_rate())
    };
    let config = cpal::StreamConfig {
        channels: canais,
        sample_rate: taxa,
        buffer_size: cpal::BufferSize::Default,
    };
    let caiu = Arc::new(Mutex::new(false));
    let caiu_erro = Arc::clone(&caiu);
    let c = Arc::clone(comum);
    let mut conversor = Conversor::novo(taxa, usize::from(canais));
    let stream = saida
        .build_output_stream::<f32, _, _>(
            config,
            move |dados: &mut [f32], info: &cpal::OutputCallbackInfo| {
                let ts = info.timestamp();
                let atraso = ts.playback.duration_since(ts.callback);
                let audivel_em = Instant::now() + atraso;
                conversor.preencher(&c, dados, audivel_em);
            },
            move |_erro| {
                *caiu_erro.lock().unwrap_or_else(|e| e.into_inner()) = true;
            },
            None,
        )
        .map_err(|e| format!("a caixa de som não abriu: {e}"))?;
    stream
        .play()
        .map_err(|e| format!("a caixa de som não começou a tocar: {e}"))?;
    Ok((stream, caiu))
}

/// Pede o som em 48 kHz estéreo e entrega no formato da caixa.
struct Conversor {
    taxa: u32,
    canais: usize,
    /// Som em 48 kHz ainda não usado (estéreo intercalado) e a posição fracionária nele.
    pendente: Vec<f32>,
    posicao: f64,
    bloco: Vec<f32>,
}

impl Conversor {
    fn novo(taxa: u32, canais: usize) -> Self {
        Self {
            taxa,
            canais,
            pendente: Vec::new(),
            posicao: 0.0,
            bloco: Vec::new(),
        }
    }

    fn preencher(&mut self, comum: &Comum, dados: &mut [f32], audivel_em: Instant) {
        let quadros = dados.len() / self.canais.max(1);
        if self.taxa == TAXA && self.canais == CANAIS {
            comum.preencher(dados, audivel_em);
            return;
        }
        if self.taxa == TAXA {
            self.bloco.resize(quadros * CANAIS, 0.0);
            comum.preencher(&mut self.bloco, audivel_em);
            for (saida, entrada) in dados
                .chunks_exact_mut(self.canais)
                .zip(self.bloco.as_chunks::<CANAIS>().0)
            {
                distribuir(entrada[0], entrada[1], saida);
            }
            return;
        }
        // Outra taxa: interpolação linear entre as amostras de 48 kHz.
        let passo = f64::from(TAXA) / f64::from(self.taxa);
        let precisa = ((quadros as f64) * passo + self.posicao).ceil() as usize + 2;
        let tem = self.pendente.len() / CANAIS;
        if tem < precisa {
            let falta = precisa - tem;
            self.bloco.resize(falta * CANAIS, 0.0);
            comum.preencher(&mut self.bloco, audivel_em);
            self.pendente.extend_from_slice(&self.bloco);
        }
        for saida in dados.chunks_exact_mut(self.canais) {
            let i = self.posicao.floor() as usize;
            let f = (self.posicao - i as f64) as f32;
            let amostra = |canal: usize| {
                let a = self
                    .pendente
                    .get(i * CANAIS + canal)
                    .copied()
                    .unwrap_or(0.0);
                let b = self
                    .pendente
                    .get((i + 1) * CANAIS + canal)
                    .copied()
                    .unwrap_or(a);
                a + (b - a) * f
            };
            distribuir(amostra(0), amostra(1), saida);
            self.posicao += passo;
        }
        let usados = self.posicao.floor() as usize;
        let usados = usados.min(self.pendente.len() / CANAIS);
        self.pendente.drain(..usados * CANAIS);
        self.posicao -= usados as f64;
    }
}

/// Estéreo para os canais da caixa: mono recebe a média; canais a mais ficam em silêncio.
fn distribuir(esquerda: f32, direita: f32, saida: &mut [f32]) {
    match saida.len() {
        0 => {}
        1 => saida[0] = (esquerda + direita) / 2.0,
        _ => {
            saida[0] = esquerda;
            saida[1] = direita;
            for resto in &mut saida[2..] {
                *resto = 0.0;
            }
        }
    }
}
