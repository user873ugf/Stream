//! O ícone perto do relógio, que existe enquanto há transmissão: mostra se está ao vivo ou
//! pausada e deixa pausar, encerrar e abrir a janela.
//!
//! Funciona com a janela minimizada ou escondida: as ordens são cumpridas na `logic` do app.

use std::sync::mpsc::{self, Receiver};

use eframe::egui;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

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

const LADO: usize = 32;

/// Uma tela com um ponto vermelho (ao vivo) ou duas barras laranja (pausada).
fn desenho(pausada: bool) -> Vec<u8> {
    let cobre = |x: f32, y: f32| -> Option<[u8; 3]> {
        // Distância até a borda de um retângulo de cantos redondos.
        let caixa = |cx: f32, cy: f32, lx: f32, ly: f32, raio: f32| {
            let (dx, dy) = ((x - cx).abs() - lx + raio, (y - cy).abs() - ly + raio);
            dx.max(dy).min(0.0) + dx.max(0.0).hypot(dy.max(0.0)) - raio
        };
        if pausada {
            if caixa(12.5, 14.0, 2.0, 5.0, 1.0) < 0.0 || caixa(19.5, 14.0, 2.0, 5.0, 1.0) < 0.0 {
                return Some([0xff, 0xb3, 0x40]);
            }
        } else if (x - 16.0).hypot(y - 14.0) < 5.0 {
            return Some([0xff, 0x5a, 0x4d]);
        }
        let tela = caixa(16.0, 14.0, 14.0, 10.5, 4.0);
        if tela < 0.0 {
            // Contorno claro e miolo escuro: aparece em barras claras e escuras.
            return Some(if tela > -2.5 {
                [0xf2, 0xf2, 0xf4]
            } else {
                [0x1c, 0x1c, 0x1e]
            });
        }
        (caixa(16.0, 28.0, 7.0, 1.5, 1.5) < 0.0).then_some([0xf2, 0xf2, 0xf4])
    };
    let mut rgba = Vec::with_capacity(LADO * LADO * 4);
    for y in 0..LADO {
        for x in 0..LADO {
            // Quatro amostras por lado do pixel, para a borda sair lisa.
            let mut soma = [0_u32; 4];
            for i in 0..16 {
                let ponto = |v: usize, i: usize| v as f32 + (i as f32 + 0.5) / 4.0;
                if let Some(cor) = cobre(ponto(x, i % 4), ponto(y, i / 4)) {
                    for (s, c) in soma.iter_mut().zip(cor) {
                        *s += u32::from(c);
                    }
                    soma[3] += 1;
                }
            }
            let n = soma[3].max(1);
            rgba.extend([
                (soma[0] / n) as u8,
                (soma[1] / n) as u8,
                (soma[2] / n) as u8,
                (soma[3] * 255 / 16) as u8,
            ]);
        }
    }
    rgba
}

fn icone(pausada: bool) -> Option<Icon> {
    Icon::from_rgba(desenho(pausada), LADO as u32, LADO as u32).ok()
}

impl IconeDaBarra {
    /// Cria o ícone. No macOS tem que ser na thread principal, que é onde o app roda.
    pub fn novo(ctx: &egui::Context) -> Option<Self> {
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
        let tray = TrayIconBuilder::new()
            .with_id("stream")
            .with_title("Stream")
            .with_menu(Box::new(menu))
            .with_icon(icone(false)?)
            .build()
            .ok()?;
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

    /// Atualiza os textos e a cor, só quando algo mudou.
    pub fn mostrar(&mut self, estado: Estado) {
        // O texto entra na conta para acompanhar a troca de idioma.
        let chave = Some((estado, t(T::AoVivo)));
        if self.mostrado == chave {
            return;
        }
        let pausada_antes = self.mostrado.map(|(e, _)| e.pausada);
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
        if pausada_antes != Some(estado.pausada) {
            let _ = self.tray.set_icon(icone(estado.pausada));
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
    fn o_icone_muda_de_cor_na_pausa() {
        let (vivo, pausado) = (desenho(false), desenho(true));
        assert_eq!(vivo.len(), LADO * LADO * 4);
        assert_ne!(vivo, pausado);
        // Canto transparente e borda clara.
        assert_eq!(vivo[3], 0);
        assert!(icone(true).is_some());
    }
}
