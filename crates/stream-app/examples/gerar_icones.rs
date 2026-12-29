//! Recria os arquivos de ícone do executável e dos instaladores a partir de `src/marca.rs`.
//! Rode na raiz do projeto quando o desenho mudar:
//!
//!     cargo run -p stream-app --example gerar_icones

#[path = "../src/marca.rs"]
#[allow(dead_code)]
mod marca;

use std::io::{Cursor, Error, Result};
use std::path::Path;

fn png(lado: u32, margem: f32) -> Result<Vec<u8>> {
    let imagem = image::RgbaImage::from_raw(lado, lado, marca::quadro(lado, margem))
        .ok_or_else(|| Error::other("tamanho errado"))?;
    let mut saida = Cursor::new(Vec::new());
    imagem
        .write_to(&mut saida, image::ImageFormat::Png)
        .map_err(Error::other)?;
    Ok(saida.into_inner())
}

/// `.ico` com uma imagem PNG por tamanho.
fn ico() -> Result<Vec<u8>> {
    let imagens = [16_u32, 20, 24, 32, 40, 48, 64, 128, 256]
        .map(|lado| png(lado, 0.0).map(|dados| (lado, dados)))
        .into_iter()
        .collect::<Result<Vec<_>>>()?;
    let mut saida = Vec::new();
    for n in [0, 1, imagens.len() as u16] {
        saida.extend(n.to_le_bytes());
    }
    let mut onde = 6 + 16 * imagens.len();
    for (lado, dados) in &imagens {
        // Zero quer dizer 256.
        let lado = *lado as u8;
        saida.extend([lado, lado, 0, 0, 1, 0, 32, 0]);
        saida.extend((dados.len() as u32).to_le_bytes());
        saida.extend((onde as u32).to_le_bytes());
        onde += dados.len();
    }
    for (_, dados) in imagens {
        saida.extend(dados);
    }
    Ok(saida)
}

/// `.icns` com a margem que a Apple pede em volta do quadrado (100 de 1024).
fn icns() -> Result<Vec<u8>> {
    let mut corpo = Vec::new();
    for (tipo, lado) in [
        (b"ic11", 32),
        (b"ic12", 64),
        (b"ic07", 128),
        (b"ic13", 256),
        (b"ic08", 256),
        (b"ic14", 512),
        (b"ic09", 512),
        (b"ic10", 1024),
    ] {
        let dados = png(lado, 100.0 / 1024.0)?;
        corpo.extend(tipo);
        corpo.extend((dados.len() as u32 + 8).to_be_bytes());
        corpo.extend(dados);
    }
    let mut saida = b"icns".to_vec();
    saida.extend((corpo.len() as u32 + 8).to_be_bytes());
    saida.extend(corpo);
    Ok(saida)
}

fn main() -> Result<()> {
    let raiz = Path::new(env!("CARGO_MANIFEST_DIR"));
    std::fs::create_dir_all(raiz.join("icones"))?;
    std::fs::write(raiz.join("icones/stream.ico"), ico()?)?;
    std::fs::write(raiz.join("../../empacotar/macos/Stream.icns"), icns()?)?;
    std::fs::write(
        raiz.join("../../empacotar/linux/stream.png"),
        png(256, 0.0)?,
    )
}
