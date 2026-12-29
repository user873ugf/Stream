//! Todos os textos da interface, em dez idiomas.
//!
//! Cada idioma é um arquivo em `idiomas/`, com uma linha `Chave = texto` por entrada. `{nome}`
//! marca onde entra um valor e `\n` quebra a linha. Os testes conferem que todos os idiomas têm
//! as mesmas chaves e os mesmos valores.

use std::fmt::Display;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

mod chaves;
pub use chaves::T;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Idioma {
    #[serde(rename = "pt")]
    Portugues,
    #[serde(rename = "en")]
    Ingles,
    #[serde(rename = "es")]
    Espanhol,
    #[serde(rename = "fr")]
    Frances,
    #[serde(rename = "de")]
    Alemao,
    #[serde(rename = "it")]
    Italiano,
    #[serde(rename = "ru")]
    Russo,
    #[serde(rename = "zh-Hans")]
    Chines,
    #[serde(rename = "ja")]
    Japones,
    #[serde(rename = "ko")]
    Coreano,
}

impl Idioma {
    pub const TODOS: [Idioma; 10] = [
        Idioma::Portugues,
        Idioma::Ingles,
        Idioma::Espanhol,
        Idioma::Frances,
        Idioma::Alemao,
        Idioma::Italiano,
        Idioma::Russo,
        Idioma::Chines,
        Idioma::Japones,
        Idioma::Coreano,
    ];

    /// Nome do idioma, nele mesmo.
    pub const fn nome(self) -> &'static str {
        match self {
            Idioma::Portugues => "Português",
            Idioma::Ingles => "English",
            Idioma::Espanhol => "Español",
            Idioma::Frances => "Français",
            Idioma::Alemao => "Deutsch",
            Idioma::Italiano => "Italiano",
            Idioma::Russo => "Русский",
            Idioma::Chines => "简体中文",
            Idioma::Japones => "日本語",
            Idioma::Coreano => "한국어",
        }
    }

    const fn arquivo(self) -> &'static str {
        match self {
            Idioma::Portugues => include_str!("../idiomas/pt.txt"),
            Idioma::Ingles => include_str!("../idiomas/en.txt"),
            Idioma::Espanhol => include_str!("../idiomas/es.txt"),
            Idioma::Frances => include_str!("../idiomas/fr.txt"),
            Idioma::Alemao => include_str!("../idiomas/de.txt"),
            Idioma::Italiano => include_str!("../idiomas/it.txt"),
            Idioma::Russo => include_str!("../idiomas/ru.txt"),
            Idioma::Chines => include_str!("../idiomas/zh-Hans.txt"),
            Idioma::Japones => include_str!("../idiomas/ja.txt"),
            Idioma::Coreano => include_str!("../idiomas/ko.txt"),
        }
    }

    /// O idioma de um código do sistema ("pt-BR", "zh_CN.UTF-8"); inglês se não houver.
    fn do_codigo(codigo: &str) -> Self {
        let lingua = codigo
            .split(['-', '_', '.', '@'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        match lingua.as_str() {
            "pt" => Idioma::Portugues,
            "es" => Idioma::Espanhol,
            "fr" => Idioma::Frances,
            "de" => Idioma::Alemao,
            "it" => Idioma::Italiano,
            "ru" => Idioma::Russo,
            "zh" => Idioma::Chines,
            "ja" => Idioma::Japones,
            "ko" => Idioma::Coreano,
            _ => Idioma::Ingles,
        }
    }

    /// O idioma do sistema.
    pub fn do_sistema() -> Self {
        sys_locale::get_locale().map_or(Idioma::Ingles, |c| Self::do_codigo(&c))
    }
}

static ATUAL: AtomicU8 = AtomicU8::new(0);

/// Troca o idioma da interface. `None`: o do sistema.
pub fn definir_idioma(idioma: Option<Idioma>) {
    ATUAL.store(
        idioma.unwrap_or_else(Idioma::do_sistema) as u8,
        Ordering::Relaxed,
    );
}

pub fn idioma() -> Idioma {
    Idioma::TODOS[usize::from(ATUAL.load(Ordering::Relaxed)) % Idioma::TODOS.len()]
}

fn entradas(arquivo: &'static str) -> impl Iterator<Item = (&'static str, &'static str)> {
    arquivo
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once(" = "))
        .map(|(chave, texto)| (chave.trim(), texto.trim()))
}

fn tabela(idioma: Idioma) -> &'static [&'static str] {
    static TABELAS: [OnceLock<Vec<&'static str>>; 10] = [const { OnceLock::new() }; 10];
    TABELAS[idioma as usize].get_or_init(|| {
        // O que faltar aparece com o nome da chave (os testes não deixam faltar).
        let mut textos: Vec<&'static str> = T::TODAS.iter().map(|c| c.nome()).collect();
        for (chave, texto) in entradas(idioma.arquivo()) {
            if let Some(i) = T::TODAS.iter().position(|c| c.nome() == chave) {
                textos[i] = if texto.contains("\\n") {
                    // Uma vez por idioma e texto, no programa inteiro.
                    Box::leak(texto.replace("\\n", "\n").into_boxed_str())
                } else {
                    texto
                };
            }
        }
        textos
    })
}

/// O texto no idioma em uso.
pub fn t(chave: T) -> &'static str {
    em(idioma(), chave)
}

/// O texto num idioma dado.
pub fn em(idioma: Idioma, chave: T) -> &'static str {
    tabela(idioma)[chave as usize]
}

/// O texto com os valores no lugar de `{nome}`.
pub fn tf(chave: T, valores: &[(&str, &dyn Display)]) -> String {
    let mut saida = String::new();
    let mut resto = t(chave);
    // Numa passada só: um valor que tenha "{…}" dentro não é trocado de novo.
    while let Some(abre) = resto.find('{') {
        saida.push_str(&resto[..abre]);
        let depois = &resto[abre..];
        let Some(fecha) = depois.find('}') else { break };
        match valores.iter().find(|(n, _)| *n == &depois[1..fecha]) {
            Some((_, v)) => saida.push_str(&v.to_string()),
            None => saida.push_str(&depois[..=fecha]),
        }
        resto = &depois[fecha + 1..];
    }
    saida.push_str(resto);
    saida
}

/// Número com o separador de decimais do idioma.
pub fn decimal(valor: f64) -> String {
    let texto = format!("{valor:.1}");
    match idioma() {
        Idioma::Ingles | Idioma::Chines | Idioma::Japones | Idioma::Coreano => texto,
        _ => texto.replace('.', ","),
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use std::collections::BTreeSet;

    fn marcas(texto: &str) -> BTreeSet<&str> {
        texto
            .split('{')
            .skip(1)
            .filter_map(|p| p.split_once('}').map(|(n, _)| n))
            .collect()
    }

    #[test]
    fn todos_os_idiomas_tem_as_mesmas_chaves_e_valores() {
        for idioma in Idioma::TODOS {
            let lista: Vec<_> = entradas(idioma.arquivo()).collect();
            let nomes: BTreeSet<_> = lista.iter().map(|(c, _)| *c).collect();
            let certos: BTreeSet<_> = T::TODAS.iter().map(|c| c.nome()).collect();
            assert_eq!(nomes.len(), lista.len(), "{idioma:?}: chave repetida");
            let faltam: Vec<_> = certos.difference(&nomes).collect();
            let sobram: Vec<_> = nomes.difference(&certos).collect();
            assert!(
                faltam.is_empty() && sobram.is_empty(),
                "{idioma:?}: faltam {faltam:?}, sobram {sobram:?}"
            );
            for chave in T::TODAS {
                let (pt, aqui) = (em(Idioma::Portugues, *chave), em(idioma, *chave));
                assert!(!aqui.is_empty(), "{idioma:?} {}", chave.nome());
                assert_eq!(marcas(pt), marcas(aqui), "{idioma:?} {}", chave.nome());
            }
        }
    }

    #[test]
    fn escolhe_pelo_codigo_do_sistema() {
        assert_eq!(Idioma::do_codigo("pt_BR.UTF-8"), Idioma::Portugues);
        assert_eq!(Idioma::do_codigo("zh-Hans-CN"), Idioma::Chines);
        assert_eq!(Idioma::do_codigo("nl-NL"), Idioma::Ingles);
    }
}
