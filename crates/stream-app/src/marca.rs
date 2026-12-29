//! A marca do Stream: duas curvas abertas em volta de uma cápsula cheia. É calculada, e não
//! guardada como imagem, para sair nítida em qualquer tamanho e na cor que a barra pedir.
//!
//! As medidas são as do desenho original, de 512 × 512. Os arquivos dos instaladores saem daqui:
//! `cargo run -p stream-app --example gerar_icones`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cor {
    Branca,
    Preta,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Miolo {
    Capsula,
    /// Duas barras no lugar da cápsula.
    Pausa,
}

const DESENHO: f32 = 512.0;
const MEIO: f32 = 256.0;
/// Da linha do meio até a borda de fora das curvas.
const RAIO: f32 = 126.75;
const MEIO_TRACO: f32 = 11.75;

/// Distância até uma linha horizontal na altura do meio, de `de` a `ate`.
fn ate_a_linha(x: f32, y: f32, de: f32, ate: f32) -> f32 {
    (x - x.clamp(de, ate)).hypot(y - MEIO)
}

/// Distância até a borda do desenho; negativa por dentro.
fn distancia(x: f32, y: f32, meio_traco: f32, miolo: Miolo) -> f32 {
    let raio = RAIO - meio_traco;
    // Onde as curvas param, de cada lado da abertura.
    let (fim, comeco) = (217.0 - meio_traco, 295.0 + meio_traco);
    let curvas = if x > fim && x < comeco {
        let ponta = |px: f32| (x - px).hypot((y - MEIO).abs() - raio);
        ponta(fim).min(ponta(comeco))
    } else {
        (ate_a_linha(x, y, 131.75, 380.0) - raio).abs()
    } - meio_traco;
    let miolo = match miolo {
        Miolo::Capsula => ate_a_linha(x, y, 184.0, 328.0) - 49.0,
        Miolo::Pausa => {
            let barra = |cx: f32| caixa(x - cx, y - MEIO, 23.0, 60.0, 10.0);
            barra(216.0).min(barra(296.0))
        }
    };
    curvas.min(miolo)
}

/// Distância até um retângulo de cantos redondos centrado na origem.
fn caixa(x: f32, y: f32, meia_largura: f32, meia_altura: f32, raio: f32) -> f32 {
    let (dx, dy) = (x.abs() - meia_largura + raio, y.abs() - meia_altura + raio);
    dx.max(dy).min(0.0) + dx.max(0.0).hypot(dy.max(0.0)) - raio
}

/// Quanto do pixel está dentro, com `d` em pixels.
fn cobertura(d: f32) -> f32 {
    (0.5 - d).clamp(0.0, 1.0)
}

fn pintar(lado: u32, pixel: impl Fn(f32, f32) -> [u8; 4]) -> Vec<u8> {
    (0..lado)
        .flat_map(|y| (0..lado).map(move |x| (x as f32 + 0.5, y as f32 + 0.5)))
        .flat_map(|(x, y)| pixel(x, y))
        .collect()
}

/// A marca numa cor só, com fundo transparente, em RGBA.
pub fn marca(lado: u32, cor: Cor, miolo: Miolo) -> Vec<u8> {
    let escala = lado as f32 / DESENHO;
    // Em tamanhos pequenos o traço engrossa para dentro, senão some.
    let traco = MEIO_TRACO.max(0.6 / escala);
    let tom = match cor {
        Cor::Branca => 255,
        Cor::Preta => 0,
    };
    pintar(lado, |x, y| {
        let d = distancia(x / escala, y / escala, traco, miolo) * escala;
        [tom, tom, tom, (cobertura(d) * 255.0).round() as u8]
    })
}

/// A marca preta num quadrado branco de cantos redondos, para onde o ícone é fixo e pode cair em
/// qualquer fundo. `margem` é a parte do lado que fica vazia em cada borda.
#[allow(dead_code)] // Só o exemplo `gerar_icones` usa.
pub fn quadro(lado: u32, margem: f32) -> Vec<u8> {
    let total = lado as f32;
    let placa = total * (1.0 - 2.0 * margem);
    let escala = placa * 0.78 / DESENHO;
    let traco = MEIO_TRACO.max(0.6 / escala);
    pintar(lado, |x, y| {
        let (x, y) = (x - total / 2.0, y - total / 2.0);
        let fundo = cobertura(caixa(x, y, placa / 2.0, placa / 2.0, placa * 0.225));
        let d = distancia(x / escala + MEIO, y / escala + MEIO, traco, Miolo::Capsula) * escala;
        let tom = ((1.0 - cobertura(d)) * 255.0).round() as u8;
        [tom, tom, tom, (fundo * 255.0).round() as u8]
    })
}

#[cfg(test)]
mod testes {
    use super::*;

    fn opaco(imagem: &[u8], x: usize, y: usize) -> bool {
        imagem[(y * 512 + x) * 4 + 3] > 127
    }

    #[test]
    fn segue_as_medidas_do_desenho_original() {
        let m = marca(512, Cor::Preta, Miolo::Capsula);
        // Pontos lidos na imagem que a pessoa mandou.
        for (x, y) in [(6, 256), (505, 256), (130, 131), (210, 141), (300, 370)] {
            assert!(opaco(&m, x, y), "faltou {x},{y}");
        }
        for (x, y) in [(136, 256), (375, 256), (256, 208), (256, 303)] {
            assert!(opaco(&m, x, y), "faltou {x},{y}");
        }
        for (x, y) in [
            (0, 0),
            (32, 256),
            (131, 256),
            (256, 141),
            (256, 201),
            (256, 370),
        ] {
            assert!(!opaco(&m, x, y), "sobrou {x},{y}");
        }
    }

    #[test]
    fn a_cor_muda_e_a_forma_nao() {
        let (branca, preta) = (
            marca(32, Cor::Branca, Miolo::Capsula),
            marca(32, Cor::Preta, Miolo::Capsula),
        );
        assert_eq!(branca.len(), 32 * 32 * 4);
        for (b, p) in branca.chunks(4).zip(preta.chunks(4)) {
            assert_eq!((b[0], p[0], b[3]), (255, 0, p[3]));
        }
        assert_ne!(branca, marca(32, Cor::Branca, Miolo::Pausa));
    }

    #[test]
    fn o_traco_nao_some_no_menor_tamanho() {
        let m = marca(16, Cor::Branca, Miolo::Capsula);
        let coluna = |x: usize| (0..16).map(|y| m[(y * 16 + x) * 4 + 3]).max();
        assert!(coluna(0) > Some(180));
        assert!(coluna(5) > Some(180));
    }
}
