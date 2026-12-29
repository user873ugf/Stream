//! As letras: as que vêm no programa (todas de licença livre, em `fontes/`), a do sistema e as
//! que a pessoa escolheu.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use eframe::egui::{FontData, FontDefinitions, FontFamily};

/// Maior arquivo de fonte aceito.
pub const MAXIMO_DA_FONTE: usize = 8 * 1024 * 1024;

const EMBUTIDAS: [(&str, &[u8]); 5] = [
    ("Inter", include_bytes!("../../fontes/inter.ttf")),
    (
        "Space Grotesk",
        include_bytes!("../../fontes/spacegrotesk.ttf"),
    ),
    ("Nunito", include_bytes!("../../fontes/nunito.ttf")),
    ("Lora", include_bytes!("../../fontes/lora.ttf")),
    (
        "JetBrains Mono",
        include_bytes!("../../fontes/jetbrainsmono.ttf"),
    ),
];

thread_local! {
    /// Famílias carregadas. O egui não aceita um nome que ele não conhece.
    static CARREGADAS: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
}

pub fn conhecida(familia: &str) -> bool {
    CARREGADAS.with(|c| c.borrow().contains(familia))
}

/// O nome para o egui: o da família, ou o da Inter se ela não está carregada.
pub fn nome_da_fonte(familia: &str) -> Arc<str> {
    if conhecida(familia) {
        familia.into()
    } else {
        "Inter".into()
    }
}

/// Confere um arquivo de fonte antes de usar: tamanho, formato e se tem letras latinas.
pub fn conferir(dados: &[u8]) -> bool {
    dados.len() <= MAXIMO_DA_FONTE
        && ttf_parser::Face::parse(dados, 0)
            .is_ok_and(|f| f.glyph_index('a').is_some() && f.glyph_index('0').is_some())
}

/// A letra dos menus do sistema, se der para achar.
fn do_sistema() -> Option<Vec<u8>> {
    let caminho = if cfg!(windows) {
        let pasta = std::env::var_os("WINDIR")?;
        Path::new(&pasta).join("Fonts").join("segoeui.ttf")
    } else if cfg!(target_os = "macos") {
        "/System/Library/Fonts/SFNS.ttf".into()
    } else {
        let saida = std::process::Command::new("fc-match")
            .args(["-f", "%{file}", "sans-serif"])
            .output()
            .ok()?;
        String::from_utf8(saida.stdout).ok()?.trim().into()
    };
    std::fs::read(caminho).ok().filter(|d| conferir(d))
}

/// Junta todas as letras. `da_pessoa` são os arquivos escolhidos por ela, já lidos.
pub fn definicoes(da_pessoa: &[(String, Vec<u8>)]) -> FontDefinitions {
    let mut d = FontDefinitions::default();
    // As do egui ficam de reserva, para os símbolos que as nossas não têm. Os idiomas que nem
    // elas cobrem (chinês, japonês, coreano) usam as letras do sistema, que o eframe procura.
    let reserva = d
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let mut nomes = BTreeSet::new();
    let mut por = |nome: &str, dados: FontData| {
        d.font_data.insert(nome.into(), Arc::new(dados));
        let mut lista = vec![nome.to_string()];
        lista.extend(reserva.iter().cloned());
        if nome == "Inter" {
            d.families.insert(FontFamily::Proportional, lista.clone());
        }
        if nome == "JetBrains Mono" {
            d.families.insert(FontFamily::Monospace, lista.clone());
        }
        d.families.insert(FontFamily::Name(nome.into()), lista);
        nomes.insert(nome.to_string());
    };
    for (nome, dados) in EMBUTIDAS {
        por(nome, FontData::from_static(dados));
    }
    if let Some(dados) = do_sistema() {
        por("system-ui", FontData::from_owned(dados));
    }
    for (nome, dados) in da_pessoa {
        if !EMBUTIDAS.iter().any(|(n, _)| n == nome) && conferir(dados) {
            por(nome, FontData::from_owned(dados.clone()));
        }
    }
    CARREGADAS.with(|c| *c.borrow_mut() = nomes);
    d
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn as_embutidas_abrem_e_lixo_nao() {
        for (nome, dados) in EMBUTIDAS {
            assert!(conferir(dados), "{nome}");
        }
        assert!(!conferir(b"nao e uma fonte"));
        assert!(!conferir(&EMBUTIDAS[0].1[..400]));
    }

    #[test]
    fn familia_desconhecida_vira_inter() {
        let _ = definicoes(&[("Ruim".into(), vec![0; 50])]);
        assert_eq!(&*nome_da_fonte("Lora"), "Lora");
        assert_eq!(&*nome_da_fonte("Ruim"), "Inter");
        for familia in stream_tema::familias() {
            assert!(conhecida(familia) || familia == "system-ui", "{familia}");
        }
    }
}
