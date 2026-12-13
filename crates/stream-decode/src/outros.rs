//! Sistemas sem decodificador ainda (Linux e macOS chegam numa fase seguinte).

use crate::QuadroDecodificado;

pub struct Motor;

impl Motor {
    pub fn abrir() -> Result<Self, String> {
        Err("a decodificação de vídeo ainda não funciona neste sistema".into())
    }

    pub fn nome(&self) -> String {
        String::new()
    }

    pub fn na_placa(&self) -> bool {
        false
    }

    pub fn decodificar(
        &mut self,
        _dados: &[u8],
        _tempo_100ns: i64,
        _saida: &mut dyn FnMut(QuadroDecodificado),
    ) -> Result<(), String> {
        Ok(())
    }
}
