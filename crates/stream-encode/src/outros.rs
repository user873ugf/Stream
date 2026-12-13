//! Sistemas sem codificação nesta versão (Linux e macOS chegam numa fase seguinte).

use stream_capture::{ConsumidorGpu, QuadroGpu};

use crate::{CodecDeVideo, Config, Destino, ErroGravacao, Pacote, Painel};

pub fn codecs_suportados() -> Vec<CodecDeVideo> {
    Vec::new()
}

pub struct Codificador;

impl Codificador {
    pub fn novo(_config: Config, _destino: Destino, painel: Painel) -> Self {
        painel.alterar(|e| {
            e.erro = Some("a codificação na placa de vídeo ainda não funciona neste sistema".into())
        });
        Codificador
    }
}

impl ConsumidorGpu for Codificador {
    fn quadro(&mut self, _quadro: &QuadroGpu<'_>) {}
}

pub struct GravadorSistema;

impl GravadorSistema {
    pub fn novo(
        _caminho: &std::path::Path,
        _largura: u32,
        _altura: u32,
        _quadros_por_segundo: u32,
    ) -> Result<Self, ErroGravacao> {
        Err(ErroGravacao(
            "gravar ainda não funciona neste sistema".into(),
        ))
    }

    pub fn escrever(&mut self, _pacote: &Pacote) -> Result<(), ErroGravacao> {
        Ok(())
    }

    pub fn segundos(&self) -> f64 {
        0.0
    }

    pub fn finalizar(self) -> Result<(), ErroGravacao> {
        Ok(())
    }
}
