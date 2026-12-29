//! Medidas mostradas na tela: quadros e bits por segundo.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::textos::decimal;

/// Quadros e bits por segundo a partir de totais, medidos a cada segundo.
#[derive(Default)]
pub struct MedidaDeTaxa {
    ultima: Option<(Instant, u64, u64)>,
    pub quadros_por_segundo: f64,
    pub bits_por_segundo: f64,
}

impl MedidaDeTaxa {
    pub fn atualizar(&mut self, quadros: u64, bytes: u64) {
        let agora = Instant::now();
        match self.ultima {
            None => self.ultima = Some((agora, quadros, bytes)),
            Some((antes, q, b)) => {
                let passou = agora.duration_since(antes).as_secs_f64();
                if passou >= 1.0 {
                    self.quadros_por_segundo = quadros.saturating_sub(q) as f64 / passou;
                    self.bits_por_segundo = bytes.saturating_sub(b) as f64 * 8.0 / passou;
                    self.ultima = Some((agora, quadros, bytes));
                }
            }
        }
    }
}

/// Trava sem se importar com um panic de outra thread.
pub fn travar<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// "8,7 Mb/s" ou "950 kb/s".
pub fn megabits(bits_por_segundo: f64) -> String {
    if bits_por_segundo >= 1_000_000.0 {
        format!("{} Mb/s", decimal(bits_por_segundo / 1_000_000.0))
    } else {
        format!("{:.0} kb/s", bits_por_segundo / 1000.0)
    }
}

/// Conta os quadros mostrados no último segundo.
#[derive(Default)]
pub struct Medidor {
    marcas: Vec<Instant>,
}

impl Medidor {
    pub fn contar(&mut self) {
        let agora = Instant::now();
        self.marcas.push(agora);
        self.marcas
            .retain(|t| agora.duration_since(*t) <= Duration::from_secs(1));
    }

    pub fn por_segundo(&self) -> f32 {
        // Se a imagem parou (tela sem mudanças), a conta cai para zero.
        self.marcas
            .iter()
            .filter(|t| t.elapsed() <= Duration::from_secs(1))
            .count() as f32
    }
}
