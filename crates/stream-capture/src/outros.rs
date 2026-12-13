//! Sistemas sem captura nesta versão (Linux e macOS chegam numa fase seguinte).

use crate::{AoChegarQuadro, ErroCaptura, Fonte, FonteId, Opcoes, Quadro};

pub fn suportado() -> bool {
    false
}

pub fn listar_fontes() -> Result<Vec<Fonte>, ErroCaptura> {
    Err(ErroCaptura::NaoSuportado)
}

pub fn esconder_da_captura(_janela: isize) -> Result<(), ErroCaptura> {
    Ok(())
}

pub struct CapturaSistema;

impl CapturaSistema {
    pub fn iniciar(
        _fonte: FonteId,
        _opcoes: Opcoes,
        _ao_chegar: AoChegarQuadro,
    ) -> Result<Self, ErroCaptura> {
        Err(ErroCaptura::NaoSuportado)
    }

    pub fn ultimo_quadro(&self) -> Option<Quadro> {
        None
    }

    pub fn erro(&self) -> Option<ErroCaptura> {
        None
    }
}
