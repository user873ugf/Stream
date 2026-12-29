//! Escolher arquivos (imagem, fonte, som, tema) sem travar a janela, com limite de tamanho.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use eframe::egui;

/// Lê um arquivo inteiro, se ele for comum e não passar do limite.
pub fn ler_com_limite(caminho: &Path, limite: usize) -> Option<Vec<u8>> {
    let arquivo = std::fs::File::open(caminho).ok()?;
    if !arquivo.metadata().ok()?.is_file() {
        return None;
    }
    let mut dados = Vec::new();
    // Um byte a mais mostra que passou, mesmo se o arquivo crescer durante a leitura.
    arquivo
        .take(limite as u64 + 1)
        .read_to_end(&mut dados)
        .ok()?;
    (dados.len() <= limite).then_some(dados)
}

/// O que veio da janela de escolha.
pub struct Escolhido {
    /// Nome sem a pasta.
    pub nome: String,
    /// `None`: grande demais ou não abriu.
    pub dados: Option<Vec<u8>>,
}

/// Janela de escolha aberta. O resultado chega por [`Pedido::pronto`].
pub struct Pedido(Receiver<Option<Escolhido>>);

fn ler(caminho: Option<PathBuf>, limite: usize) -> Option<Escolhido> {
    let caminho = caminho?;
    Some(Escolhido {
        nome: caminho
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        dados: ler_com_limite(&caminho, limite),
    })
}

/// Onde a janela de escolha roda: no macOS ela só existe na thread principal.
fn fora_da_tela(tarefa: impl FnOnce() + Send + 'static) {
    if cfg!(target_os = "macos") {
        tarefa();
    } else {
        std::thread::spawn(tarefa);
    }
}

impl Pedido {
    pub fn abrir(
        ctx: &egui::Context,
        tipo: &str,
        extensoes: &'static [&'static str],
        limite: usize,
    ) -> Self {
        let (manda, recebe) = mpsc::channel();
        let (ctx, tipo) = (ctx.clone(), tipo.to_string());
        fora_da_tela(move || {
            let caminho = rfd::FileDialog::new()
                .add_filter(tipo, extensoes)
                .pick_file();
            let _ = manda.send(ler(caminho, limite));
            ctx.request_repaint();
        });
        Self(recebe)
    }

    /// `None` enquanto a pessoa escolhe; `Some(None)` se ela desistiu.
    pub fn pronto(&self) -> Option<Option<Escolhido>> {
        match self.0.try_recv() {
            Ok(r) => Some(r),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(None),
        }
    }
}

/// Pergunta onde salvar e grava um texto.
pub fn salvar(nome: String, extensao: &'static str, texto: String) {
    fora_da_tela(move || {
        if let Some(caminho) = rfd::FileDialog::new()
            .add_filter("Stream", &[extensao])
            .set_file_name(nome)
            .save_file()
        {
            let _ = std::fs::write(caminho, texto);
        }
    });
}
