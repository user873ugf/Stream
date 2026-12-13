//! Wayland: pede ao sistema (portal `org.freedesktop.portal.ScreenCast`) para a pessoa escolher a
//! tela ou a janela. O portal devolve um nó do PipeWire e uma conexão (descritor de arquivo) por
//! onde a imagem chega. A sessão do portal precisa continuar aberta enquanto a captura existir.

use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

use ashpd::desktop::screencast::{
    CursorMode, Screencast, SelectSourcesOptions, SourceType, StartCastOptions,
};

use crate::ErroCaptura;

/// Uma sessão aberta. Fecha (e o sistema para de mostrar o aviso de captura) ao ser descartada.
pub struct Sessao {
    fd: OwnedFd,
    no: u32,
    fechar: Option<mpsc::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Sessao {
    /// Conexão com o PipeWire. O `pipewiresrc` faz uma cópia dela; esta continua nossa.
    pub fn fd(&self) -> i32 {
        self.fd.as_raw_fd()
    }

    /// Nó do PipeWire com a imagem escolhida.
    pub fn no(&self) -> u32 {
        self.no
    }
}

impl Drop for Sessao {
    fn drop(&mut self) {
        drop(self.fechar.take());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn erro(e: ashpd::Error) -> ErroCaptura {
    match e {
        ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled) => {
            ErroCaptura::Sistema("a escolha da tela foi cancelada".into())
        }
        outro => ErroCaptura::Sistema(format!(
            "o portal de captura de tela do sistema não respondeu ({outro}); confira se o \
             xdg-desktop-portal está instalado"
        )),
    }
}

/// Mostra a janela de escolha do sistema e espera a resposta (bloqueia esta thread).
pub fn abrir(mostrar_cursor: bool) -> Result<Sessao, ErroCaptura> {
    let (resposta, recebe_resposta) = mpsc::channel();
    let (fechar, recebe_fechar) = mpsc::channel::<()>();
    let thread = thread::Builder::new()
        .name("sessao-portal".into())
        .spawn(move || {
            pollster::block_on(async move {
                let resultado = async {
                    let portal = Screencast::new().await?;
                    let sessao = portal.create_session(Default::default()).await?;
                    let cursor = if mostrar_cursor {
                        CursorMode::EMBEDDED
                    } else {
                        CursorMode::HIDDEN
                    };
                    portal
                        .select_sources(
                            &sessao,
                            SelectSourcesOptions::default()
                                .set_cursor_mode(cursor)
                                .set_sources(SourceType::MONITOR | SourceType::WINDOW)
                                .set_multiple(false),
                        )
                        .await?
                        .response()?;
                    let escolha = portal
                        .start(&sessao, None, StartCastOptions::default())
                        .await?
                        .response()?;
                    let no = escolha
                        .streams()
                        .first()
                        .map(|s| s.pipe_wire_node_id())
                        .ok_or(ashpd::Error::NoResponse)?;
                    let fd = portal
                        .open_pipe_wire_remote(&sessao, Default::default())
                        .await?;
                    Ok::<_, ashpd::Error>((sessao, fd, no))
                }
                .await;
                match resultado {
                    Ok((sessao, fd, no)) => {
                        let _ = resposta.send(Ok((fd, no)));
                        // Segura a sessão até a captura acabar.
                        let _ = recebe_fechar.recv();
                        let _ = sessao.close().await;
                    }
                    Err(e) => {
                        let _ = resposta.send(Err(erro(e)));
                    }
                }
            });
        })
        .map_err(|e| ErroCaptura::Sistema(e.to_string()))?;
    let (fd, no) = recebe_resposta
        .recv()
        .map_err(|_| ErroCaptura::Sistema("o portal de captura parou".into()))??;
    Ok(Sessao {
        fd,
        no,
        fechar: Some(fechar),
        thread: Some(thread),
    })
}
