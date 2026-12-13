//! Junta o som capturado (blocos de tamanho qualquer) em pacotes Opus de 20 ms, cada um com o
//! momento da primeira amostra no relógio do PC.

use opus_pure::{Application, MAX_PACKET_BYTES, OpusEncoder};

use crate::{AMOSTRAS_POR_PACOTE, CANAIS, PacoteDeAudio, TAXA, amostras_em_100ns};

/// Taxa do Opus: 128 kb/s em estéreo é transparente para música e jogos.
const BITS_POR_SEGUNDO: i32 = 128_000;

/// Diferença entre o tempo esperado e o recebido a partir da qual o som é tratado como
/// interrompido (o pacote em andamento é fechado com silêncio e o relógio recomeça).
const TOLERANCIA_100NS: i64 = 200_000;

pub struct Empacotador {
    encoder: OpusEncoder,
    /// Amostras intercaladas (E, D, E, D...) ainda sem pacote.
    acumulado: Vec<f32>,
    /// Momento da primeira amostra de `acumulado`.
    inicio: Option<i64>,
    saida: Vec<u8>,
}

impl Empacotador {
    pub fn novo() -> Result<Self, String> {
        let mut encoder = OpusEncoder::new(TAXA as i32, CANAIS, Application::Audio)
            .map_err(|e| format!("não deu para abrir o codificador Opus: {e}"))?;
        encoder.bitrate_bps = BITS_POR_SEGUNDO;
        Ok(Self {
            encoder,
            acumulado: Vec::with_capacity(AMOSTRAS_POR_PACOTE * CANAIS * 2),
            inicio: None,
            saida: vec![0; MAX_PACKET_BYTES],
        })
    }

    /// Recebe um bloco capturado. `tempo_100ns` é o momento da primeira amostra; `interrompido`
    /// avisa que o sistema perdeu som antes deste bloco. Chama `entregar` para cada pacote pronto.
    pub fn bloco(
        &mut self,
        amostras: &[f32],
        tempo_100ns: i64,
        interrompido: bool,
        entregar: &mut dyn FnMut(PacoteDeAudio),
    ) {
        let esperado = self
            .inicio
            .map(|inicio| inicio + amostras_em_100ns(self.acumulado.len() / CANAIS));
        let continua = !interrompido
            && esperado.is_some_and(|esperado| (tempo_100ns - esperado).abs() <= TOLERANCIA_100NS);
        if !continua {
            self.fechar(entregar);
            self.inicio = Some(tempo_100ns);
        }
        self.acumulado.extend_from_slice(amostras);
        let tamanho = AMOSTRAS_POR_PACOTE * CANAIS;
        while self.acumulado.len() >= tamanho {
            self.codificar(entregar);
        }
    }

    /// Fecha o pacote em andamento completando com silêncio.
    pub fn fechar(&mut self, entregar: &mut dyn FnMut(PacoteDeAudio)) {
        if !self.acumulado.is_empty() {
            self.acumulado.resize(AMOSTRAS_POR_PACOTE * CANAIS, 0.0);
            self.codificar(entregar);
        }
        self.acumulado.clear();
        self.inicio = None;
    }

    fn codificar(&mut self, entregar: &mut dyn FnMut(PacoteDeAudio)) {
        let tamanho = AMOSTRAS_POR_PACOTE * CANAIS;
        let inicio = self.inicio.unwrap_or_default();
        let resultado = self.encoder.encode(
            &self.acumulado[..tamanho],
            AMOSTRAS_POR_PACOTE,
            &mut self.saida,
        );
        self.acumulado.drain(..tamanho);
        self.inicio = Some(inicio + amostras_em_100ns(AMOSTRAS_POR_PACOTE));
        if let Ok(n) = resultado {
            entregar(PacoteDeAudio {
                dados: self.saida[..n].to_vec(),
                tempo_100ns: inicio,
            });
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn senoide(amostras: usize, fase: &mut f32) -> Vec<f32> {
        let mut v = Vec::with_capacity(amostras * CANAIS);
        for _ in 0..amostras {
            let x = (*fase).sin() * 0.3;
            *fase += 2.0 * std::f32::consts::PI * 440.0 / TAXA as f32;
            v.extend_from_slice(&[x, x]);
        }
        v
    }

    #[test]
    fn blocos_de_10_ms_viram_pacotes_de_20_ms_com_o_tempo_certo() {
        let mut e = Empacotador::novo().unwrap();
        let mut pacotes = Vec::new();
        let mut fase = 0.0;
        let inicio = 123_456_789;
        for n in 0..10 {
            let bloco = senoide(480, &mut fase);
            e.bloco(&bloco, inicio + n * 100_000, false, &mut |p| {
                pacotes.push(p)
            });
        }
        assert_eq!(pacotes.len(), 5);
        for (n, p) in pacotes.iter().enumerate() {
            assert_eq!(p.tempo_100ns, inicio + n as i64 * 200_000);
            assert!(!p.dados.is_empty());
        }
    }

    #[test]
    fn interrupcao_fecha_o_pacote_e_recomeca_o_relogio() {
        let mut e = Empacotador::novo().unwrap();
        let mut pacotes = Vec::new();
        let mut fase = 0.0;
        e.bloco(&senoide(480, &mut fase), 0, false, &mut |p| pacotes.push(p));
        assert!(pacotes.is_empty());
        // Um segundo sem som (o Windows não manda nada quando nada toca).
        e.bloco(&senoide(960, &mut fase), 10_000_000, false, &mut |p| {
            pacotes.push(p)
        });
        assert_eq!(pacotes.len(), 2);
        assert_eq!(pacotes[0].tempo_100ns, 0);
        assert_eq!(pacotes[1].tempo_100ns, 10_000_000);
    }

    #[test]
    fn opus_volta_ao_som_original() {
        let mut e = Empacotador::novo().unwrap();
        let mut pacotes = Vec::new();
        let mut fase = 0.0;
        let original = senoide(AMOSTRAS_POR_PACOTE * 10, &mut fase);
        e.bloco(&original, 0, false, &mut |p| pacotes.push(p));
        let mut d = opus_pure::OpusDecoder::new(TAXA as i32, CANAIS).unwrap();
        let mut energia = 0.0f32;
        let mut saida = vec![0.0; AMOSTRAS_POR_PACOTE * CANAIS];
        for p in &pacotes {
            let n = d.decode(&p.dados, AMOSTRAS_POR_PACOTE, &mut saida).unwrap();
            assert_eq!(n, AMOSTRAS_POR_PACOTE);
            energia += saida.iter().map(|x| x * x).sum::<f32>();
        }
        let energia_original: f32 = original.iter().map(|x| x * x).sum();
        let razao = energia / energia_original;
        assert!((0.7..1.3).contains(&razao), "energia {razao}");
    }
}
