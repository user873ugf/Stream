//! Ganho com limitador: deixa o som mais alto (até 500 %) sem estourar.
//!
//! Multiplica pelo ganho e, se o pico passar do limiar, abaixa na hora (ataque instantâneo) e volta
//! devagar (soltura de ~150 ms), com o mesmo fator nos dois canais para não mudar o estéreo. Com
//! ganho 1 e o som abaixo do limiar, a saída é idêntica à entrada.

use crate::{CANAIS, TAXA};

/// Pico máximo da saída (um pouco abaixo de 1 para sobrar folga na conversão para 16 bits).
pub const LIMIAR: f32 = 0.97;

/// Tempo para o limitador voltar depois de um pico.
const SOLTURA_SEGUNDOS: f32 = 0.150;

/// Maior ganho aceito (500 %).
pub const GANHO_MAXIMO: f32 = 5.0;

#[derive(Debug, Clone)]
pub struct Limitador {
    /// Redução aplicada agora (1 = nenhuma).
    fator: f32,
    /// Quanto o fator anda em direção ao alvo a cada quadro, na soltura.
    soltura: f32,
}

impl Default for Limitador {
    fn default() -> Self {
        Self::novo()
    }
}

impl Limitador {
    pub fn novo() -> Self {
        Self {
            fator: 1.0,
            soltura: 1.0 - (-1.0 / (SOLTURA_SEGUNDOS * TAXA as f32)).exp(),
        }
    }

    /// Aplica `ganho` a `amostras` (intercaladas, estéreo), no lugar.
    pub fn processar(&mut self, amostras: &mut [f32], ganho: f32) {
        let ganho = if ganho.is_finite() {
            ganho.clamp(0.0, GANHO_MAXIMO)
        } else {
            1.0
        };
        for quadro in amostras.as_chunks_mut::<CANAIS>().0 {
            let pico = quadro.iter().fold(0.0f32, |m, x| m.max(x.abs())) * ganho;
            let alvo = if pico > LIMIAR { LIMIAR / pico } else { 1.0 };
            if alvo < self.fator {
                self.fator = alvo;
            } else {
                self.fator += (alvo - self.fator) * self.soltura;
            }
            let multiplicador = ganho * self.fator;
            for x in quadro.iter_mut() {
                *x = (*x * multiplicador).clamp(-LIMIAR, LIMIAR);
            }
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn senoide(amplitude: f32, quadros: usize) -> Vec<f32> {
        (0..quadros)
            .flat_map(|i| {
                let x = (i as f32 * 2.0 * std::f32::consts::PI * 440.0 / TAXA as f32).sin();
                [x * amplitude, x * amplitude * 0.5]
            })
            .collect()
    }

    fn pico(amostras: &[f32]) -> f32 {
        amostras.iter().fold(0.0f32, |m, x| m.max(x.abs()))
    }

    #[test]
    fn ganho_5_com_som_cheio_nunca_passa_do_limiar() {
        let mut l = Limitador::novo();
        let mut som = senoide(1.0, TAXA as usize);
        l.processar(&mut som, 5.0);
        assert!(pico(&som) <= LIMIAR, "pico {}", pico(&som));
        assert!(pico(&som) > 0.9);
    }

    #[test]
    fn som_baixo_com_ganho_5_fica_5_vezes_mais_alto() {
        let mut l = Limitador::novo();
        let original = senoide(0.1, 4_800);
        let mut som = original.clone();
        l.processar(&mut som, 5.0);
        for (a, b) in original.iter().zip(&som) {
            assert!((a * 5.0 - b).abs() < 1e-6);
        }
        assert!((pico(&som) - 0.5).abs() < 0.01);
    }

    #[test]
    fn ganho_1_nao_altera_o_som() {
        let mut l = Limitador::novo();
        let original = senoide(0.9, 4_800);
        let mut som = original.clone();
        l.processar(&mut som, 1.0);
        assert_eq!(som, original);
    }

    #[test]
    fn ganho_0_da_silencio() {
        let mut l = Limitador::novo();
        let mut som = senoide(1.0, 4_800);
        l.processar(&mut som, 0.0);
        assert!(som.iter().all(|x| *x == 0.0));
    }

    #[test]
    fn depois_de_um_pico_o_ganho_volta() {
        let mut l = Limitador::novo();
        let mut alto = senoide(1.0, 4_800);
        l.processar(&mut alto, 5.0);
        // Um segundo de som baixo: o limitador já soltou e o ganho inteiro volta.
        let mut baixo = senoide(0.1, TAXA as usize);
        l.processar(&mut baixo, 5.0);
        let fim = &baixo[baixo.len() - 4_800 * CANAIS..];
        assert!((pico(fim) - 0.5).abs() < 0.01, "pico {}", pico(fim));
    }
}
