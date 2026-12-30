//! Descobre se a barra de tarefas do sistema é clara ou escura e percebe quando ela muda, para o
//! ícone nunca sumir nela.
//!
//! - Windows: o "modo padrão do Windows", que pinta a barra e é separado do modo dos aplicativos.
//!   Com a cor de destaque na barra o Windows continua no modo escuro e escreve em branco.
//! - Linux: a preferência de cores do portal do sistema. Sem preferência, conta como escura: é
//!   como vêm a Waybar e a barra do GNOME.
//! - macOS: não precisa. O próprio sistema pinta o ícone da barra de menus e escolhe o do Dock.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui;

use crate::marca::Cor;

pub struct CorDaBarra {
    clara: Arc<AtomicBool>,
}

impl CorDaBarra {
    /// Começa a acompanhar. `ctx` é acordado quando a cor muda.
    pub fn nova(ctx: &egui::Context) -> Self {
        let clara = Arc::new(AtomicBool::new(sistema::agora()));
        let (nossa, ctx) = (Arc::clone(&clara), ctx.clone());
        // Sem a thread, fica a cor lida agora.
        let _ = std::thread::Builder::new()
            .name("cor da barra".into())
            .spawn(move || {
                sistema::acompanhar(|agora| {
                    if nossa.swap(agora, Ordering::Relaxed) != agora {
                        ctx.request_repaint();
                    }
                });
            });
        Self { clara }
    }

    /// A cor do ícone que aparece bem na barra de agora.
    pub fn do_icone(&self) -> Cor {
        if self.clara.load(Ordering::Relaxed) {
            Cor::Preta
        } else {
            Cor::Branca
        }
    }
}

#[cfg(windows)]
mod sistema {
    use std::time::Duration;

    const CHAVE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

    /// Antes de existir o modo claro (Windows 10 1903) a barra era sempre escura.
    pub fn agora() -> bool {
        windows_registry::CURRENT_USER
            .open(CHAVE)
            .and_then(|c| c.get_u32("SystemUsesLightTheme"))
            .is_ok_and(|v| v != 0)
    }

    pub fn acompanhar(avisar: impl Fn(bool)) {
        loop {
            std::thread::sleep(Duration::from_secs(1));
            avisar(agora());
        }
    }
}

#[cfg(target_os = "linux")]
mod sistema {
    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::{OwnedValue, Value};

    const GRUPO: &str = "org.freedesktop.appearance";
    const NOME: &str = "color-scheme";

    /// Quem responde é a thread: perguntar aqui poderia atrasar a abertura do app.
    pub fn agora() -> bool {
        false
    }

    /// 0 é sem preferência, 1 escuro e 2 claro. A leitura antiga embrulha o valor duas vezes.
    pub(super) fn claro(valor: &Value<'_>) -> bool {
        match valor {
            Value::Value(dentro) => claro(dentro),
            Value::U32(n) => *n == 2,
            _ => false,
        }
    }

    pub fn acompanhar(avisar: impl Fn(bool)) {
        let _ = ouvir(&avisar);
    }

    fn ouvir(avisar: &impl Fn(bool)) -> zbus::Result<()> {
        let portal = Proxy::new(
            &Connection::session()?,
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Settings",
        )?;
        // Ouve antes de perguntar, para não perder uma mudança entre as duas coisas.
        let mudancas = portal.receive_signal("SettingChanged")?;
        if let Ok(valor) = portal.call::<_, _, OwnedValue>("Read", &(GRUPO, NOME)) {
            avisar(claro(&valor));
        }
        for m in mudancas {
            let corpo = m.body();
            if let Ok((grupo, nome, valor)) = corpo.deserialize::<(&str, &str, Value<'_>)>()
                && (grupo, nome) == (GRUPO, NOME)
            {
                avisar(claro(&valor));
            }
        }
        Ok(())
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod sistema {
    pub fn agora() -> bool {
        false
    }

    pub fn acompanhar(_avisar: impl Fn(bool)) {}
}

#[cfg(all(test, target_os = "linux"))]
mod testes {
    use super::sistema::claro;
    use zbus::zvariant::Value;

    #[test]
    fn so_o_claro_declarado_conta_como_claro() {
        assert!(claro(&Value::U32(2)));
        assert!(claro(&Value::Value(Box::new(Value::U32(2)))));
        assert!(!claro(&Value::U32(0)));
        assert!(!claro(&Value::U32(1)));
        assert!(!claro(&Value::from("claro")));
    }
}
