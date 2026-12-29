//! Teste rápido, sem interface: lista as fontes e captura a primeira por alguns segundos.
//!
//! ```text
//! cargo run -p stream-capture --example captura -- 3
//! ```

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use stream_capture::{Captura, ConsumidorGpu, Opcoes, QuadroGpu};

struct Contador(Arc<AtomicU64>);

impl ConsumidorGpu for Contador {
    fn quadro(&mut self, _quadro: &QuadroGpu<'_>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

fn main() {
    let segundos: u64 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(3);
    let fontes = stream_capture::listar_fontes().expect("listar fontes");
    for f in &fontes {
        println!("{:?}: {} ({})", f.id, f.aplicativo, f.titulo);
    }
    let fonte = fontes.first().expect("alguma fonte");
    let quadros = Arc::new(AtomicU64::new(0));
    let captura = Captura::iniciar(
        fonte.id,
        Opcoes::default(),
        Arc::new(|| {}),
        Some(Box::new(Contador(Arc::clone(&quadros)))),
    )
    .expect("capturar");
    let inicio = Instant::now();
    let mut previas = 0;
    let mut tamanho = (0, 0);
    while inicio.elapsed() < Duration::from_secs(segundos) {
        std::thread::sleep(Duration::from_millis(10));
        if let Some(e) = captura.erro() {
            panic!("erro: {e}");
        }
        if let Some(q) = captura.ultimo_quadro() {
            previas += 1;
            tamanho = (q.largura_original, q.altura_original);
        }
    }
    let n = quadros.load(Ordering::Relaxed);
    println!(
        "{} × {}: {n} quadros para o encoder ({:.1}/s), {previas} prévias",
        tamanho.0,
        tamanho.1,
        n as f64 / segundos as f64
    );
}
