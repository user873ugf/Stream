//! Temas que vêm com o programa.

use crate::folha::{Folha, Parte, Seletor};

/// Famílias de letra que o app traz dentro dele, mais a do sistema.
pub const fn familias() -> [&'static str; 6] {
    [
        "Inter",
        "Space Grotesk",
        "Nunito",
        "Lora",
        "JetBrains Mono",
        "system-ui",
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Pronto {
    Escuro,
    Claro,
    AzulNoite,
    Neon,
    Jardim,
    Horizonte,
}

struct Base {
    familia: &'static str,
    fundo: &'static str,
    painel: &'static str,
    coluna: &'static str,
    texto: &'static str,
    apagado: &'static str,
    botao: &'static str,
    linha: &'static str,
}

impl Pronto {
    pub const TODOS: [Pronto; 6] = [
        Pronto::Escuro,
        Pronto::Claro,
        Pronto::AzulNoite,
        Pronto::Neon,
        Pronto::Jardim,
        Pronto::Horizonte,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Pronto::Escuro => "escuro",
            Pronto::Claro => "claro",
            Pronto::AzulNoite => "azul-noite",
            Pronto::Neon => "neon",
            Pronto::Jardim => "jardim",
            Pronto::Horizonte => "horizonte",
        }
    }

    pub fn de_id(id: &str) -> Option<Self> {
        Self::TODOS.into_iter().find(|p| p.id() == id)
    }

    fn base(self) -> Base {
        let escuro = Base {
            familia: "Inter",
            fundo: "#1c1c1e",
            painel: "#242426",
            coluna: "#242426",
            texto: "#f5f5f7",
            apagado: "#a8a8ad",
            botao: "#343437",
            linha: "#38383a",
        };
        match self {
            Pronto::Escuro => escuro,
            Pronto::Claro => Base {
                fundo: "#f5f5f7",
                painel: "#ffffff",
                coluna: "#ffffff",
                texto: "#1d1d1f",
                apagado: "#66666b",
                botao: "#e6e6eb",
                linha: "#dcdce1",
                ..escuro
            },
            Pronto::AzulNoite => Base {
                fundo: "#141b2b",
                painel: "#1a2336",
                coluna: "#1a2336",
                texto: "#eef2fb",
                apagado: "#9aa7c2",
                botao: "#273352",
                linha: "#2a3650",
                ..escuro
            },
            Pronto::Neon => Base {
                familia: "JetBrains Mono",
                fundo: "linear-gradient(150deg, #0b0f1a, #1b1140)",
                painel: "#10142a",
                coluna: "#10142a",
                texto: "#e8fbff",
                apagado: "#a4b4d6",
                botao: "#131a38",
                linha: "#35e0d0",
            },
            Pronto::Jardim => Base {
                familia: "Nunito",
                fundo: "#dfeee2",
                painel: "#f6fbf6",
                coluna: "#cfe4d4",
                texto: "#173a26",
                apagado: "#466552",
                botao: "#bcdcc5",
                linha: "#a9ccb3",
            },
            Pronto::Horizonte => Base {
                familia: "Space Grotesk",
                fundo: "linear-gradient(180deg, #27406b, #1d3154, #12203a)",
                painel: "#0f1b30",
                coluna: "#0f1b30",
                texto: "#ffffff",
                apagado: "#c6d2e6",
                botao: "#0f1b30",
                linha: "#5b7096",
            },
        }
    }

    pub fn folha(self) -> Folha {
        let b = self.base();
        let mut folha = Folha::default();
        let mut por = |parte: Parte, valores: &[(&str, &str)]| {
            for (nome, valor) in valores {
                let entrou = folha.definir(Seletor::geral(parte), nome, valor);
                debug_assert!(entrou, "{parte:?} {nome}: {valor}");
            }
        };
        for (parte, tamanho, peso, cor) in [
            (Parte::Titlebar, "12", "500", b.apagado),
            (Parte::Sidebar, "13", "500", b.texto),
            (Parte::Heading, "20", "600", b.texto),
            (Parte::Text, "13", "400", b.apagado),
            (Parte::Button, "14", "500", b.texto),
        ] {
            por(
                parte,
                &[
                    ("font-family", b.familia),
                    ("font-size", tamanho),
                    ("font-weight", peso),
                    ("font-style", "normal"),
                    ("color", cor),
                    ("letter-spacing", "0"),
                    ("text-transform", "none"),
                ],
            );
        }
        for (parte, fundo) in [
            (Parte::Window, b.fundo),
            (Parte::Panel, b.painel),
            (Parte::Sidebar, b.coluna),
            (Parte::Button, b.botao),
        ] {
            por(
                parte,
                &[
                    ("background", fundo),
                    ("background-size", "cover"),
                    ("background-blur", "0"),
                    ("background-dim", "0"),
                    ("background-opacity", "100"),
                ],
            );
        }
        for (parte, tipo, raio) in [
            (Parte::Window, "none", "0"),
            (Parte::Panel, "solid", "14"),
            (Parte::Sidebar, "none", "0"),
            (Parte::Video, "none", "10"),
            (Parte::Button, "none", "10"),
        ] {
            por(
                parte,
                &[
                    ("border-style", tipo),
                    ("border-width", "1"),
                    ("border-color", b.linha),
                    ("border-radius", raio),
                    ("box-shadow", "none"),
                ],
            );
        }
        por(Parte::Sidebar, &[("position", "left"), ("width", "196")]);
        por(
            Parte::Icon,
            &[
                ("style", "none"),
                ("size", "18"),
                ("color", b.texto),
                ("position", "left"),
                ("show", "button"),
                ("broadcast", "tv"),
                ("watch", "play"),
                ("settings", "engrenagem"),
            ],
        );
        por(
            Parte::Home,
            &[
                ("layout", "column"),
                ("align", "center"),
                ("justify", "center"),
                ("gap", "10"),
                ("order", "broadcast watch settings"),
            ],
        );
        match self {
            Pronto::Escuro | Pronto::Claro | Pronto::AzulNoite => {}
            Pronto::Neon => {
                por(
                    Parte::Button,
                    &[
                        ("border-style", "solid"),
                        ("border-radius", "4"),
                        ("box-shadow", "0 0 18px #35e0d066"),
                    ],
                );
                por(Parte::Icon, &[("style", "line"), ("color", b.linha)]);
            }
            Pronto::Jardim => {
                por(
                    Parte::Button,
                    &[("border-radius", "22"), ("font-weight", "700")],
                );
                por(Parte::Sidebar, &[("position", "right")]);
                por(
                    Parte::Icon,
                    &[("style", "duotone"), ("show", "button sidebar")],
                );
            }
            Pronto::Horizonte => {
                por(Parte::Panel, &[("background-opacity", "88")]);
                por(Parte::Button, &[("border-style", "solid")]);
                por(Parte::Home, &[("layout", "row")]);
                por(
                    Parte::Icon,
                    &[("style", "filled"), ("position", "top"), ("size", "24")],
                );
                por(Parte::Sidebar, &[("position", "top")]);
            }
        }
        folha
    }
}
