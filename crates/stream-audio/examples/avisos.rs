//! Confere que a captura do PC inteiro não pega os avisos do próprio app:
//! `cargo run -p stream-audio --example avisos`. Toca só um aviso e mostra o nível capturado.

use std::thread::sleep;
use std::time::Duration;

use stream_audio::avisos::Pronto;
use stream_audio::{Avisador, CapturaDeSom, FonteDeSom};

fn main() {
    let captura = CapturaDeSom::iniciar(FonteDeSom::PcInteiro, Box::new(|_| {})).unwrap();
    sleep(Duration::from_secs(2));
    let medir = |quando: &str| {
        let mut maior = 0.0f32;
        for _ in 0..150 {
            maior = maior.max(captura.estado().nivel);
            sleep(Duration::from_millis(10));
        }
        let e = captura.estado();
        println!(
            "{quando}: nível {maior:.3}, inclui o Stream: {}, {} pacotes, erro {:?}",
            e.inclui_o_stream, e.pacotes, e.erro
        );
    };
    medir("sem tocar aviso");
    let avisador = Avisador::default();
    avisador.tocar(&Pronto::Sino.amostras(), 1.0);
    medir("tocando aviso");
}
