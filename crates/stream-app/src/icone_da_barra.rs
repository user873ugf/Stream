//! O ícone perto do relógio, que existe enquanto há transmissão: mostra se está ao vivo ou
//! pausada e deixa pausar, encerrar e abrir a janela.
//!
//! Funciona com a janela minimizada ou escondida: as ordens são cumpridas na `logic` do app.

use std::sync::mpsc::{self, Receiver};

use eframe::egui;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::marca::{Cor, Miolo, marca};
use crate::textos::{T, t, tf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ordem {
    Pausar,
    Encerrar,
    Overlays,
    Abrir,
}

/// O que o ícone mostra agora.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Estado {
    pub pausada: bool,
    pub pessoas: usize,
    /// `None`: a pessoa não usa overlays.
    pub overlays: Option<bool>,
    /// A que aparece bem na barra. No macOS não vale: o sistema pinta o ícone.
    pub cor: Cor,
}

pub struct IconeDaBarra {
    tray: TrayIcon,
    estado: MenuItem,
    pausar: MenuItem,
    encerrar: MenuItem,
    overlays: MenuItem,
    abrir: MenuItem,
    mostrado: Option<(Estado, &'static str)>,
    ordens: Receiver<Ordem>,
}

/// O Windows mostra a imagem como ela vem: tem que ser do tamanho certo. As outras barras reduzem.
fn lado() -> u32 {
    stream_capture::lado_do_icone_pequeno().unwrap_or(64)
}

/// A marca do Stream; na pausa, com duas barras no meio.
fn icone(pausada: bool, cor: Cor) -> Option<Icon> {
    let miolo = if pausada {
        Miolo::Pausa
    } else {
        Miolo::Capsula
    };
    let lado = lado();
    Icon::from_rgba(marca(lado, cor, miolo), lado, lado).ok()
}

impl IconeDaBarra {
    /// Cria o ícone. No macOS tem que ser na thread principal, que é onde o app roda.
    pub fn novo(ctx: &egui::Context, cor: Cor) -> Option<Self> {
        let menu = Menu::new();
        let item = |ligado| MenuItem::new("", ligado, None);
        let (estado, pausar, encerrar, overlays, abrir) =
            (item(false), item(true), item(true), item(true), item(true));
        menu.append_items(&[
            &estado,
            &PredefinedMenuItem::separator(),
            &pausar,
            &encerrar,
            &overlays,
            &PredefinedMenuItem::separator(),
            &abrir,
        ])
        .ok()?;
        let (manda, ordens) = mpsc::channel();
        let nomes = [
            (pausar.id().clone(), Ordem::Pausar),
            (encerrar.id().clone(), Ordem::Encerrar),
            (overlays.id().clone(), Ordem::Overlays),
            (abrir.id().clone(), Ordem::Abrir),
        ];
        let (manda_2, ctx_2) = (manda.clone(), ctx.clone());
        let ctx = ctx.clone();
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
            if let Some((_, ordem)) = nomes.iter().find(|(id, _)| *id == e.id) {
                let _ = manda.send(*ordem);
                ctx.request_repaint();
            }
        })));
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            if matches!(e, TrayIconEvent::DoubleClick { .. }) {
                let _ = manda_2.send(Ordem::Abrir);
                ctx_2.request_repaint();
            }
        }));
        let construtor = TrayIconBuilder::new()
            .with_id("stream")
            .with_title("Stream")
            .with_menu(Box::new(menu))
            .with_icon(icone(false, cor)?);
        // Modelo: o macOS pinta o ícone conforme a barra de menus.
        #[cfg(target_os = "macos")]
        let construtor = construtor.with_icon_templated(icone(false, cor)?);
        let tray = construtor.build().ok()?;
        // No macOS o título apareceria escrito ao lado do ícone.
        if cfg!(target_os = "macos") {
            tray.set_title(None::<&str>);
        }
        Some(Self {
            tray,
            estado,
            pausar,
            encerrar,
            overlays,
            abrir,
            mostrado: None,
            ordens,
        })
    }

    pub fn ordens(&self) -> Vec<Ordem> {
        self.ordens.try_iter().collect()
    }

    /// Atualiza os textos e o desenho, só quando algo mudou.
    pub fn mostrar(&mut self, estado: Estado) {
        // O texto entra na conta para acompanhar a troca de idioma.
        let chave = Some((estado, t(T::AoVivo)));
        if self.mostrado == chave {
            return;
        }
        let desenho_antes = self.mostrado.map(|(e, _)| (e.pausada, e.cor));
        self.mostrado = chave;
        let situacao = t(if estado.pausada {
            T::Pausada
        } else {
            T::AoVivo
        });
        let pessoas = match estado.pessoas {
            0 => t(T::NinguemAssistindo).to_string(),
            1 => t(T::UmaPessoa).to_string(),
            n => tf(T::NPessoas, &[("n", &n)]),
        };
        let texto = format!("{situacao} · {pessoas}");
        let _ = self.tray.set_tooltip(Some(format!("Stream: {texto}")));
        self.estado.set_text(texto);
        self.pausar.set_text(t(if estado.pausada {
            T::Retomar
        } else {
            T::Pausar
        }));
        self.encerrar.set_text(t(T::EncerrarStream));
        self.overlays.set_enabled(estado.overlays.is_some());
        self.overlays.set_text(t(if estado.overlays == Some(false) {
            T::MostrarOverlays
        } else {
            T::EsconderOverlays
        }));
        self.abrir.set_text(t(T::AbrirOStream));
        if desenho_antes != Some((estado.pausada, estado.cor)) {
            let novo = icone(estado.pausada, estado.cor);
            #[cfg(target_os = "macos")]
            let _ = self.tray.set_icon_templated(novo);
            #[cfg(not(target_os = "macos"))]
            let _ = self.tray.set_icon(novo);
        }
    }
}

/// Há onde mostrar o ícone? Windows e macOS sempre têm. No Linux depende da barra: a Waybar (com
/// o módulo `tray`) e o KDE têm; o GNOME, só com extensão. Sem isso, fechar a janela esconderia
/// uma transmissão que ninguém veria.
pub fn ha_onde_mostrar() -> bool {
    #[cfg(target_os = "linux")]
    {
        let pergunta = || -> zbus::Result<bool> {
            let sessao = zbus::blocking::connection::Builder::session()?
                .method_timeout(std::time::Duration::from_millis(500))
                .build()?;
            zbus::blocking::Proxy::new(
                &sessao,
                "org.kde.StatusNotifierWatcher",
                "/StatusNotifierWatcher",
                "org.kde.StatusNotifierWatcher",
            )?
            .get_property("IsStatusNotifierHostRegistered")
        };
        pergunta().unwrap_or(false)
    }
    #[cfg(not(target_os = "linux"))]
    true
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn existe_nas_duas_cores_e_na_pausa() {
        for cor in [Cor::Branca, Cor::Preta] {
            assert!(icone(false, cor).is_some());
            assert!(icone(true, cor).is_some());
        }
    }
}
