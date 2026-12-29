//! Nome dos aplicativos no Linux: os arquivos `.desktop` ligam a classe da janela ("brave-browser")
//! ao nome que a pessoa conhece ("Brave").

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use stream_core::nome_amigavel;

/// Nome para mostrar de uma classe de janela (`WM_CLASS`).
pub fn nome(classe: &str) -> String {
    if classe.is_empty() {
        return String::new();
    }
    static NOMES: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    let nomes = NOMES.get_or_init(|| Mutex::new(ler_todos()));
    let nomes = nomes.lock().unwrap_or_else(|e| e.into_inner());
    nomes
        .get(&classe.to_lowercase())
        .map_or_else(|| nome_amigavel(classe), |n| nome_amigavel(n))
}

fn pastas() -> Vec<PathBuf> {
    let casa = std::env::var_os("HOME").map(PathBuf::from);
    let minha = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| casa.map(|c| c.join(".local/share")));
    let sistema = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    minha
        .into_iter()
        .chain(sistema.split(':').map(PathBuf::from))
        .chain([PathBuf::from("/var/lib/flatpak/exports/share")])
        .map(|p| p.join("applications"))
        .collect()
}

/// Classe em minúsculas → nome, de todos os `.desktop`. A pasta da pessoa vale primeiro.
fn ler_todos() -> HashMap<String, String> {
    let mut nomes = HashMap::new();
    for pasta in pastas() {
        let Ok(arquivos) = std::fs::read_dir(pasta) else {
            continue;
        };
        for arquivo in arquivos.flatten().take(5000) {
            let caminho = arquivo.path();
            if caminho.extension().is_none_or(|e| e != "desktop") {
                continue;
            }
            let Ok(texto) = std::fs::read_to_string(&caminho) else {
                continue;
            };
            let Some((nome, classe)) = ler(&texto) else {
                continue;
            };
            let chaves = [
                classe,
                caminho
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned()),
            ];
            for chave in chaves.into_iter().flatten() {
                nomes
                    .entry(chave.to_lowercase())
                    .or_insert_with(|| nome.clone());
            }
        }
    }
    nomes
}

/// `Name` e `StartupWMClass` da primeira seção de um `.desktop`.
fn ler(texto: &str) -> Option<(String, Option<String>)> {
    let mut nome = None;
    let mut classe = None;
    let mut dentro = false;
    for linha in texto.lines().map(str::trim) {
        if linha.starts_with('[') {
            if dentro {
                break;
            }
            dentro = linha == "[Desktop Entry]";
        } else if dentro && let Some((chave, valor)) = linha.split_once('=') {
            match chave.trim() {
                "Name" => nome = Some(valor.trim().to_string()),
                "StartupWMClass" => classe = Some(valor.trim().to_string()),
                _ => {}
            }
        }
    }
    Some((nome.filter(|n| !n.is_empty())?, classe))
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn le_o_nome_do_programa() {
        let texto = "[Desktop Entry]\nName=Brave Web Browser\nName[pt]=Outro\n\
                     StartupWMClass=brave-browser\n[Desktop Action nova]\nName=Nova janela\n";
        assert_eq!(
            ler(texto),
            Some(("Brave Web Browser".into(), Some("brave-browser".into())))
        );
        assert_eq!(ler("[Outra]\nName=x"), None);
        assert_eq!(nome("programa-que-nao-existe"), "Programa que nao existe");
    }
}
