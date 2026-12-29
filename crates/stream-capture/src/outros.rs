//! Sistemas sem captura (fora Windows, Linux e macOS).

use std::marker::PhantomData;

use crate::{
    AoChegarQuadro, AreaDaTela, Borda, ConsumidorGpu, ErroCaptura, Fonte, FonteId, Icone,
    JanelaNaCaptura, Opcoes, Quadro,
};

/// Sem captura neste sistema, nunca é criado.
pub struct QuadroGpu<'a> {
    _nunca: PhantomData<&'a ()>,
}

pub fn suportado() -> bool {
    false
}

pub fn listar_fontes() -> Result<Vec<Fonte>, ErroCaptura> {
    Err(ErroCaptura::NaoSuportado)
}

pub fn icone(_janela: isize) -> Option<Icone> {
    None
}

pub fn esconder_da_captura(
    _janela: isize,
    _esconder: bool,
) -> Result<JanelaNaCaptura, ErroCaptura> {
    Ok(JanelaNaCaptura::Visivel)
}

pub fn borda_pode_ser_desligada() -> bool {
    false
}

pub fn area_util_do_monitor(_x: i32, _y: i32) -> Option<AreaDaTela> {
    None
}

pub struct CapturaSistema;

impl CapturaSistema {
    pub fn iniciar(
        _fonte: FonteId,
        _opcoes: Opcoes,
        _ao_chegar: AoChegarQuadro,
        _consumidor: Option<Box<dyn ConsumidorGpu>>,
    ) -> Result<Self, ErroCaptura> {
        Err(ErroCaptura::NaoSuportado)
    }

    pub fn ultimo_quadro(&self) -> Option<Quadro> {
        None
    }

    pub fn borda(&self) -> Borda {
        Borda::Mostrando
    }

    pub fn erro(&self) -> Option<ErroCaptura> {
        None
    }
}
