//! X11: lista de monitores (RandR) e janelas (`_NET_CLIENT_LIST`), e o `ximagesrc` de cada fonte.

use gstreamer as gst;
use gstreamer::prelude::*;
use x11rb::connection::Connection;
use x11rb::protocol::randr::{ConnectionExt as _, MonitorInfo};
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, MapState, Window};
use x11rb::rust_connection::RustConnection;

use crate::{AreaDaTela, ErroCaptura, Fonte, FonteId, Opcoes};

fn erro(e: impl std::fmt::Display) -> ErroCaptura {
    ErroCaptura::Sistema(format!("X11: {e}"))
}

struct X {
    conexao: RustConnection,
    raiz: Window,
}

impl X {
    fn abrir() -> Result<Self, ErroCaptura> {
        let (conexao, tela) = x11rb::connect(None).map_err(erro)?;
        let raiz = conexao.setup().roots[tela].root;
        Ok(Self { conexao, raiz })
    }

    fn atomo(&self, nome: &str) -> Option<u32> {
        Some(
            self.conexao
                .intern_atom(false, nome.as_bytes())
                .ok()?
                .reply()
                .ok()?
                .atom,
        )
    }

    fn monitores(&self) -> Result<Vec<MonitorInfo>, ErroCaptura> {
        Ok(self
            .conexao
            .randr_get_monitors(self.raiz, true)
            .map_err(erro)?
            .reply()
            .map_err(erro)?
            .monitors)
    }

    fn nome_do_atomo(&self, atomo: u32) -> String {
        self.conexao
            .get_atom_name(atomo)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| String::from_utf8_lossy(&r.name).into_owned())
            .unwrap_or_default()
    }

    fn propriedade(&self, janela: Window, nome: &str, tipo: u32) -> Option<Vec<u8>> {
        let atomo = self.atomo(nome)?;
        let resposta = self
            .conexao
            .get_property(false, janela, atomo, tipo, 0, 4096)
            .ok()?
            .reply()
            .ok()?;
        Some(resposta.value)
    }

    fn propriedade_32(&self, janela: Window, nome: &str) -> Vec<u32> {
        let Some(atomo) = self.atomo(nome) else {
            return Vec::new();
        };
        self.conexao
            .get_property(false, janela, atomo, AtomEnum::ANY, 0, 4096)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().map(|v| v.collect()))
            .unwrap_or_default()
    }

    fn titulo(&self, janela: Window) -> String {
        let utf8 = self.atomo("UTF8_STRING").unwrap_or(0);
        let titulo = self
            .propriedade(janela, "_NET_WM_NAME", utf8)
            .filter(|v| !v.is_empty())
            .or_else(|| self.propriedade(janela, "WM_NAME", AtomEnum::ANY.into()))
            .unwrap_or_default();
        String::from_utf8_lossy(&titulo).trim().to_string()
    }

    /// Nome do programa: a classe do `WM_CLASS` ("firefox", "Steam").
    fn programa(&self, janela: Window) -> String {
        let classe = self
            .propriedade(janela, "WM_CLASS", AtomEnum::STRING.into())
            .unwrap_or_default();
        classe
            .split(|b| *b == 0)
            .rfind(|p| !p.is_empty())
            .map(|p| String::from_utf8_lossy(p).into_owned())
            .unwrap_or_default()
    }
}

/// Monitores primeiro (na ordem do RandR), depois as janelas com título, sem as do próprio app.
pub fn listar() -> Result<Vec<Fonte>, ErroCaptura> {
    let x = X::abrir()?;
    let mut fontes = Vec::new();
    for (i, m) in x.monitores()?.iter().enumerate() {
        let nome = x.nome_do_atomo(m.name);
        let mut detalhe = format!("{} × {}", m.width, m.height);
        if m.primary {
            detalhe.push_str(" · principal");
        }
        if !nome.is_empty() {
            detalhe.push_str(&format!(" · {nome}"));
        }
        fontes.push(Fonte {
            id: FonteId::Monitor(i as isize),
            nome: format!("Monitor {}", i + 1),
            detalhe,
        });
    }
    let meu_pid = std::process::id();
    for janela in x.propriedade_32(x.raiz, "_NET_CLIENT_LIST") {
        let visivel = x
            .conexao
            .get_window_attributes(janela)
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some_and(|a| a.map_state == MapState::VIEWABLE);
        if !visivel || x.propriedade_32(janela, "_NET_WM_PID").first() == Some(&meu_pid) {
            continue;
        }
        let titulo = x.titulo(janela);
        if titulo.is_empty() {
            continue;
        }
        fontes.push(Fonte {
            id: FonteId::Janela(janela as isize),
            nome: titulo,
            detalhe: x.programa(janela),
        });
    }
    Ok(fontes)
}

/// O `ximagesrc` que captura a fonte.
pub fn fonte(fonte: FonteId, opcoes: Opcoes) -> Result<gst::Element, ErroCaptura> {
    let elemento = gst::ElementFactory::make("ximagesrc")
        .property("use-damage", false)
        .property("show-pointer", opcoes.mostrar_cursor)
        .build()
        .map_err(|e| ErroCaptura::Sistema(e.to_string()))?;
    match fonte {
        FonteId::Monitor(i) => {
            let x = X::abrir()?;
            let monitores = x.monitores()?;
            let m = usize::try_from(i)
                .ok()
                .and_then(|i| monitores.get(i))
                .ok_or(ErroCaptura::FonteIndisponivel)?;
            let (x0, y0) = (i32::from(m.x).max(0), i32::from(m.y).max(0));
            elemento.set_property_from_str("startx", &x0.to_string());
            elemento.set_property_from_str("starty", &y0.to_string());
            elemento.set_property_from_str("endx", &(x0 + i32::from(m.width) - 1).to_string());
            elemento.set_property_from_str("endy", &(y0 + i32::from(m.height) - 1).to_string());
        }
        FonteId::Janela(id) => {
            let x = X::abrir()?;
            let existe = x
                .conexao
                .get_window_attributes(id as Window)
                .ok()
                .and_then(|c| c.reply().ok())
                .is_some();
            if !existe {
                return Err(ErroCaptura::FonteIndisponivel);
            }
            elemento.set_property_from_str("xid", &id.to_string());
        }
    }
    Ok(elemento)
}

/// O monitor que contém o ponto (ou o mais perto dele).
pub fn area_do_monitor(px: i32, py: i32) -> Option<AreaDaTela> {
    let x = X::abrir().ok()?;
    let areas: Vec<AreaDaTela> = x
        .monitores()
        .ok()?
        .iter()
        .map(|m| AreaDaTela {
            esquerda: i32::from(m.x),
            topo: i32::from(m.y),
            direita: i32::from(m.x) + i32::from(m.width),
            baixo: i32::from(m.y) + i32::from(m.height),
        })
        .collect();
    let distancia = |a: &AreaDaTela| {
        let dx = (a.esquerda - px).max(0).max(px - a.direita);
        let dy = (a.topo - py).max(0).max(py - a.baixo);
        i64::from(dx) * i64::from(dx) + i64::from(dy) * i64::from(dy)
    };
    areas.into_iter().min_by_key(distancia)
}
