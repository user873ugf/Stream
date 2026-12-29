//! Valores aceitos em cada propriedade. Nada fora desta lista passa.

use crate::estilo::Glifo;
use crate::folha::Parte;

/// Cor com transparência.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Cor(pub [u8; 4]);

impl Cor {
    pub const TRANSPARENTE: Cor = Cor([0, 0, 0, 0]);

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self([r, g, b, 255])
    }

    /// `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `transparent` ou um dos nomes comuns.
    pub fn ler(texto: &str) -> Option<Self> {
        let texto = texto.trim();
        if let Some(hex) = texto.strip_prefix('#') {
            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let curto = |i: usize| u8::from_str_radix(&hex[i..=i], 16).ok().map(|v| v * 17);
            let longo = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
            return Some(Self(match hex.len() {
                3 => [curto(0)?, curto(1)?, curto(2)?, 255],
                4 => [curto(0)?, curto(1)?, curto(2)?, curto(3)?],
                6 => [longo(0)?, longo(2)?, longo(4)?, 255],
                8 => [longo(0)?, longo(2)?, longo(4)?, longo(6)?],
                _ => return None,
            }));
        }
        Some(match texto.to_ascii_lowercase().as_str() {
            "transparent" => Self::TRANSPARENTE,
            "black" => Self::rgb(0, 0, 0),
            "white" => Self::rgb(255, 255, 255),
            "gray" | "grey" => Self::rgb(128, 128, 128),
            "red" => Self::rgb(255, 0, 0),
            "green" => Self::rgb(0, 128, 0),
            "blue" => Self::rgb(0, 0, 255),
            "yellow" => Self::rgb(255, 255, 0),
            "orange" => Self::rgb(255, 165, 0),
            "purple" => Self::rgb(128, 0, 128),
            "pink" => Self::rgb(255, 192, 203),
            "cyan" => Self::rgb(0, 255, 255),
            _ => return None,
        })
    }

    /// `#rrggbb`, com a transparência só quando ela existe.
    pub fn escrever(self) -> String {
        let [r, g, b, a] = self.0;
        if a == 255 {
            format!("#{r:02x}{g:02x}{b:02x}")
        } else {
            format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
        }
    }

    fn luminancia(self) -> f64 {
        let canal = |v: u8| {
            let v = f64::from(v) / 255.0;
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * canal(self.0[0]) + 0.7152 * canal(self.0[1]) + 0.0722 * canal(self.0[2])
    }

    /// Contraste da WCAG: 1 (iguais) a 21 (preto no branco).
    pub fn contraste(self, outra: Cor) -> f64 {
        let (a, b) = (self.luminancia(), outra.luminancia());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// Mistura com outra: `quanto` 0 é esta, 1 é a outra.
    pub fn misturar(self, outra: Cor, quanto: f32) -> Cor {
        let q = quanto.clamp(0.0, 1.0);
        let mut c = [0; 4];
        for (i, v) in c.iter_mut().enumerate() {
            *v = (f32::from(self.0[i]) * (1.0 - q) + f32::from(outra.0[i]) * q).round() as u8;
        }
        Cor(c)
    }
}

/// O que uma propriedade aceita.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Aceita {
    Px(f32, f32),
    Porcento(f32, f32),
    Um(&'static [&'static str]),
    Cor,
    Familia,
    Fundo,
    Sombra,
    Glifo,
    /// Lugares onde os ícones aparecem.
    Onde,
    Ordem,
}

const FONTE: &[(&str, Aceita)] = &[
    ("font-family", Aceita::Familia),
    ("font-size", Aceita::Px(8.0, 48.0)),
    (
        "font-weight",
        Aceita::Um(&["300", "400", "500", "600", "700", "800"]),
    ),
    ("font-style", Aceita::Um(&["normal", "italic"])),
    ("color", Aceita::Cor),
    ("letter-spacing", Aceita::Px(-2.0, 8.0)),
    (
        "text-transform",
        Aceita::Um(&["none", "uppercase", "lowercase"]),
    ),
];

const BORDA: &[(&str, Aceita)] = &[
    (
        "border-style",
        Aceita::Um(&["none", "solid", "dashed", "dotted", "double"]),
    ),
    ("border-width", Aceita::Px(0.0, 12.0)),
    ("border-color", Aceita::Cor),
    ("border-radius", Aceita::Px(0.0, 40.0)),
    ("box-shadow", Aceita::Sombra),
];

const FUNDO: &[(&str, Aceita)] = &[
    ("background", Aceita::Fundo),
    (
        "background-size",
        Aceita::Um(&["cover", "contain", "repeat"]),
    ),
    ("background-blur", Aceita::Px(0.0, 30.0)),
    ("background-dim", Aceita::Porcento(0.0, 90.0)),
    ("background-opacity", Aceita::Porcento(0.0, 100.0)),
];

const COLUNA: &[(&str, Aceita)] = &[
    ("position", Aceita::Um(&["left", "right", "top", "bottom"])),
    ("width", Aceita::Px(120.0, 260.0)),
];

const ICONE: &[(&str, Aceita)] = &[
    (
        "style",
        Aceita::Um(&["none", "thin", "line", "bold", "filled", "duotone"]),
    ),
    ("size", Aceita::Px(10.0, 48.0)),
    ("color", Aceita::Cor),
    ("position", Aceita::Um(&["left", "right", "top"])),
    ("show", Aceita::Onde),
    ("broadcast", Aceita::Glifo),
    ("watch", Aceita::Glifo),
    ("settings", Aceita::Glifo),
];

const INICIO: &[(&str, Aceita)] = &[
    ("layout", Aceita::Um(&["column", "row", "grid"])),
    ("align", Aceita::Um(&["start", "center", "end"])),
    ("justify", Aceita::Um(&["start", "center", "end"])),
    ("gap", Aceita::Px(0.0, 48.0)),
    ("order", Aceita::Ordem),
];

/// Grupos de propriedades de cada parte.
const fn grupos(parte: Parte) -> &'static [&'static [(&'static str, Aceita)]] {
    match parte {
        Parte::Window | Parte::Panel => &[FUNDO, BORDA],
        // Sem fundo próprio: a barra segue sempre o fundo principal.
        Parte::Titlebar | Parte::Heading | Parte::Text => &[FONTE],
        Parte::Sidebar => &[FONTE, FUNDO, BORDA, COLUNA],
        Parte::Video => &[BORDA],
        Parte::Button => &[FONTE, FUNDO, BORDA],
        Parte::Icon => &[ICONE],
        Parte::Home => &[INICIO],
    }
}

/// Propriedades que uma parte aceita, na ordem em que são escritas.
pub fn propriedades(parte: Parte) -> impl Iterator<Item = &'static str> {
    grupos(parte).iter().flat_map(|g| g.iter()).map(|(n, _)| *n)
}

pub(crate) fn achar(parte: Parte, nome: &str) -> Option<(&'static str, Aceita)> {
    grupos(parte)
        .iter()
        .flat_map(|g| g.iter())
        .find(|(n, _)| *n == nome)
        .copied()
}

/// Número com ou sem a unidade; `None` se não for um número comum.
pub(crate) fn numero(texto: &str, unidade: &str) -> Option<f32> {
    let texto = texto.trim();
    let texto = texto.strip_suffix(unidade).unwrap_or(texto).trim_end();
    let limpo = texto.strip_prefix('-').unwrap_or(texto);
    // Nada de "inf", "nan" ou "1e9": só dígitos e um ponto.
    if limpo.is_empty()
        || limpo.len() > 8
        || !limpo.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    {
        return None;
    }
    texto.parse().ok().filter(|v: &f32| v.is_finite())
}

impl Aceita {
    /// Confere e devolve o valor na forma padrão, ou `None`.
    pub(crate) fn conferir(self, valor: &str) -> Option<String> {
        let valor = valor.trim();
        if valor.is_empty() || valor.len() > 300 {
            return None;
        }
        match self {
            Aceita::Px(min, max) => numero(valor, "px")
                .filter(|v| (min..=max).contains(v))
                .map(|v| format!("{v}px")),
            Aceita::Porcento(min, max) => numero(valor, "%")
                .filter(|v| (min..=max).contains(v))
                .map(|v| format!("{v}%")),
            Aceita::Um(opcoes) => opcoes
                .iter()
                .find(|o| o.eq_ignore_ascii_case(valor))
                .map(|o| (*o).to_string()),
            Aceita::Cor => Cor::ler(valor).map(Cor::escrever),
            Aceita::Familia => {
                let nome = valor.trim_matches(['"', '\'']).trim();
                (!nome.is_empty()
                    && nome.chars().count() <= 60
                    && nome
                        .chars()
                        .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.')))
                .then(|| nome.to_string())
            }
            Aceita::Fundo => crate::estilo::Pintura::ler(valor).map(|p| p.escrever()),
            Aceita::Sombra => crate::estilo::Sombra::ler_lista(valor)
                .map(|s| crate::estilo::Sombra::escrever_lista(&s)),
            Aceita::Glifo => Glifo::ler(valor).map(|g| g.nome().to_string()),
            Aceita::Onde => {
                if valor == "none" {
                    return Some("none".into());
                }
                let mut nomes: Vec<&str> = valor.split_whitespace().collect();
                nomes.sort_unstable();
                nomes.dedup();
                nomes
                    .iter()
                    .all(|n| ["button", "heading", "sidebar", "titlebar"].contains(n))
                    .then(|| nomes.join(" "))
            }
            Aceita::Ordem => {
                let nomes: Vec<&str> = valor.split_whitespace().collect();
                let mut ordenados = nomes.clone();
                ordenados.sort_unstable();
                (ordenados == ["broadcast", "settings", "watch"]).then(|| nomes.join(" "))
            }
        }
    }

    /// Exemplo do que é aceito, para a mensagem de erro (igual em todos os idiomas).
    pub(crate) fn exemplo(self) -> String {
        match self {
            Aceita::Px(min, max) => format!("{min}px … {max}px"),
            Aceita::Porcento(min, max) => format!("{min}% … {max}%"),
            Aceita::Um(opcoes) => opcoes.join(" | "),
            Aceita::Cor => "#ff8800".into(),
            Aceita::Familia => "Inter".into(),
            Aceita::Fundo => "#1c1c1e | linear-gradient(135deg, #111, #333) | \
                              radial-gradient(#111, #333) | dots(#111, #333) | grid(#111, #333) | \
                              stripes(#111, #333) | url(imagem)"
                .into(),
            Aceita::Sombra => "none | 0 12px 32px #00000066 | inset 0 1px 0 #ffffff40".into(),
            Aceita::Glifo => Glifo::TODOS.map(Glifo::nome).join(" | "),
            Aceita::Onde => "none | button sidebar heading titlebar".into(),
            Aceita::Ordem => "broadcast watch settings".into(),
        }
    }
}
