//! Nomes de pessoas: limpeza para mostrar e comparação para achar imitações.

use unicode_normalization::UnicodeNormalization;

/// Caracteres que não aparecem ou que mudam a ordem do texto: servem para disfarçar um nome.
pub fn invisivel(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{115F}' | '\u{1160}' | '\u{17B4}'
            | '\u{17B5}' | '\u{180B}'..='\u{180F}' | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}' | '\u{FFA0}' | '\u{FFF0}'..='\u{FFFB}'
            | '\u{E0000}'..='\u{E0FFF}')
}

/// Nome mostrado aos outros: sem quebras de linha nem caracteres invisíveis, até 40 letras.
pub fn limpar_nome(nome: &str) -> String {
    let limpo: String = nome.nfc().filter(|c| !invisivel(*c)).take(40).collect();
    let limpo = limpo.split_whitespace().collect::<Vec<_>>().join(" ");
    if limpo.is_empty() {
        "Sem nome".into()
    } else {
        limpo
    }
}

/// Dois nomes que uma pessoa leria como o mesmo: ignora maiúsculas, acentos, espaços,
/// pontuação e letras de outros alfabetos com o mesmo desenho ("Аna" com A cirílico).
pub fn mesmo_nome(a: &str, b: &str) -> bool {
    esqueleto(a) == esqueleto(b)
}

fn esqueleto(nome: &str) -> String {
    let minusculo: String = limpar_nome(nome).nfkc().collect::<String>().to_lowercase();
    let desenho: String = unicode_security::skeleton(&minusculo).collect();
    let letras: String = desenho
        .to_lowercase()
        .nfkd()
        .filter(|c| c.is_alphanumeric())
        .collect();
    // Um nome só com símbolos (ex.: emoji) não pode virar vazio e bater com qualquer outro.
    if letras.is_empty() { minusculo } else { letras }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn nome_limpo() {
        assert_eq!(limpar_nome("  Ana\n\u{7}  "), "Ana");
        assert_eq!(limpar_nome("A\u{200B}na\u{202E}"), "Ana");
        assert_eq!(limpar_nome("\u{200B}"), "Sem nome");
        assert_eq!(limpar_nome(&"x".repeat(100)).len(), 40);
    }

    #[test]
    fn acha_imitacoes() {
        for imitacao in [
            "ana",
            "ANA",
            "\u{0410}na",
            "An\u{0430}",
            "A na",
            "Aná",
            "Ana.",
        ] {
            assert!(mesmo_nome("Ana", imitacao), "{imitacao}");
        }
        assert!(!mesmo_nome("Ana", "Bia"));
        assert!(!mesmo_nome("🎮", "🎧"));
    }
}
