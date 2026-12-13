//! Sistemas sem som (fora Windows, Linux e macOS).

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crate::{AMOSTRAS_POR_PACOTE, AppComSom, CANAIS, Comum, Controle, ErroAudio, FonteDeSom};

pub fn suportado() -> bool {
    false
}

pub fn suporta_som_de_aplicativo() -> bool {
    false
}

pub fn listar_aplicativos() -> Result<Vec<AppComSom>, ErroAudio> {
    Err(ErroAudio("o som não funciona neste sistema".into()))
}

pub fn processo_da_janela(_janela: isize) -> Option<(u32, String)> {
    None
}

pub fn capturar(
    _fonte: FonteDeSom,
    _controle: &Controle,
    _ao_capturar: &mut dyn FnMut(&[f32], i64, bool),
) -> Result<(), String> {
    Err("o som não funciona neste sistema".into())
}

/// Sem caixa de som: o som segue o mesmo caminho (fila, sincronia, volume) e é descartado.
pub fn tocar(comum: &Comum) {
    comum.definir_erro(Some("o som não toca neste sistema".into()));
    let mut pcm = vec![0.0; AMOSTRAS_POR_PACOTE * CANAIS];
    while !comum.parar.load(Ordering::Relaxed) {
        comum.preencher(&mut pcm, Instant::now());
        std::thread::sleep(Duration::from_millis(20));
    }
}
