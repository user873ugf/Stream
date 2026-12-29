//! A chave secreta da identidade, guardada como cada sistema protege melhor:
//!
//! - Windows: cifrada pelo DPAPI, só abre na conta desta pessoa;
//! - macOS: nas Chaves (Keychain); se elas não deixarem, num arquivo só da pessoa;
//! - Linux: num arquivo que só a pessoa lê (modo 0600).
//!
//! Quem tem a chave se passa pela pessoa. Por isso um arquivo que não abre nunca é apagado: ele
//! ganha outro nome e o app avisa na tela que a identidade mudou.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use stream_net::Identidade;

const ARQUIVO: &str = "identidade.chave";

/// O que contar para a pessoa depois de ler a chave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AvisoDaChave {
    /// O arquivo estava estragado: foi guardado com outro nome e nasceu outra identidade.
    Trocada { copia: PathBuf },
    /// O sistema não deixou abrir a chave agora. Vale uma identidade provisória, e nada foi
    /// apagado: na próxima vez pode funcionar.
    Trancada,
    /// A identidade nova não pôde ser guardada.
    NaoGravou(String),
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn de_hex(texto: &str) -> Option<Vec<u8>> {
    let texto = texto.trim();
    if !texto.len().is_multiple_of(2) || !texto.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..texto.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&texto[i..i + 2], 16).ok())
        .collect()
}

pub fn de_hex_32(texto: &str) -> Option<[u8; 32]> {
    de_hex(texto)?.try_into().ok()
}

/// Grava sem nunca deixar um arquivo pela metade: escreve ao lado, confirma no disco e troca.
/// `privado`: só a pessoa pode ler.
pub fn gravar(caminho: &Path, dados: &[u8], privado: bool) -> std::io::Result<()> {
    let mut provisorio = caminho.as_os_str().to_owned();
    provisorio.push(".novo");
    let provisorio = PathBuf::from(provisorio);
    // Sobra de uma gravação interrompida.
    let _ = std::fs::remove_file(&provisorio);
    let mut opcoes = std::fs::OpenOptions::new();
    opcoes.write(true).create_new(true);
    #[cfg(unix)]
    if privado {
        use std::os::unix::fs::OpenOptionsExt as _;
        opcoes.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = privado;
    let resultado = opcoes.open(&provisorio).and_then(|mut arquivo| {
        arquivo.write_all(dados)?;
        arquivo.sync_all()?;
        drop(arquivo);
        std::fs::rename(&provisorio, caminho)
    });
    if resultado.is_err() {
        let _ = std::fs::remove_file(&provisorio);
    }
    resultado
}

/// Dá outro nome a um arquivo que não abriu, sem apagar nada.
pub fn guardar_estragado(caminho: &Path) -> Option<PathBuf> {
    (1..1000).find_map(|n| {
        let mut nome = caminho.file_name()?.to_owned();
        nome.push(format!(".estragado-{n}"));
        let copia = caminho.with_file_name(nome);
        (!copia.exists() && std::fs::rename(caminho, &copia).is_ok()).then_some(copia)
    })
}

/// O que o arquivo diz.
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    expect(dead_code, reason = "no Linux a chave fica num arquivo só da pessoa")
)]
enum Lida {
    Chave([u8; 32]),
    /// Texto puro, de uma versão antiga: guardar de novo, protegida.
    Antiga([u8; 32]),
    Estragada,
    Trancada,
}

#[cfg(windows)]
mod sistema {
    use super::{Lida, de_hex, de_hex_32, hex};
    use windows_dpapi::{Scope, decrypt_data, encrypt_data};

    const MARCA: &str = "dpapi:";

    pub fn proteger(chave: &[u8; 32]) -> Result<String, String> {
        encrypt_data(chave, Scope::User, None)
            .map(|c| format!("{MARCA}{}", hex(&c)))
            .map_err(|e| e.to_string())
    }

    pub fn ler(texto: &str) -> Lida {
        let Some(cifrada) = texto.trim().strip_prefix(MARCA) else {
            return de_hex_32(texto).map_or(Lida::Estragada, Lida::Antiga);
        };
        let Some(cifrada) = de_hex(cifrada) else {
            return Lida::Estragada;
        };
        match decrypt_data(&cifrada, Scope::User, None) {
            Ok(chave) => chave.try_into().map_or(Lida::Estragada, Lida::Chave),
            Err(_) => Lida::Trancada,
        }
    }
}

#[cfg(target_os = "macos")]
mod sistema {
    use super::{Lida, de_hex_32, hex};
    use security_framework::passwords::{get_generic_password, set_generic_password};

    const MARCA: &str = "keychain";
    const SERVICO: &str = "Stream";
    const CONTA: &str = "identidade";

    pub fn proteger(chave: &[u8; 32]) -> Result<String, String> {
        // Confere a volta: sem isso, um Mac que guarda e não devolve perderia a identidade.
        let guardou = set_generic_password(SERVICO, CONTA, chave).is_ok()
            && get_generic_password(SERVICO, CONTA).is_ok_and(|c| c == chave);
        Ok(if guardou { MARCA.into() } else { hex(chave) })
    }

    pub fn ler(texto: &str) -> Lida {
        if texto.trim() != MARCA {
            return de_hex_32(texto).map_or(Lida::Estragada, Lida::Antiga);
        }
        match get_generic_password(SERVICO, CONTA) {
            Ok(chave) => chave.try_into().map_or(Lida::Estragada, Lida::Chave),
            Err(_) => Lida::Trancada,
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod sistema {
    use super::{Lida, de_hex_32, hex};

    pub fn proteger(chave: &[u8; 32]) -> Result<String, String> {
        Ok(hex(chave))
    }

    pub fn ler(texto: &str) -> Lida {
        de_hex_32(texto).map_or(Lida::Estragada, Lida::Chave)
    }
}

fn guardar(caminho: &Path, chave: &[u8; 32]) -> Result<(), String> {
    let texto = sistema::proteger(chave)?;
    gravar(caminho, texto.as_bytes(), true).map_err(|e| e.to_string())
}

/// Só a pessoa lê o arquivo, mesmo que ele tenha vindo de uma versão que não cuidava disso.
fn fechar_para_os_outros(caminho: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(caminho, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = caminho;
}

/// Lê a identidade da pasta do perfil, ou cria uma.
pub fn carregar(pasta: &Path) -> (Identidade, Option<AvisoDaChave>) {
    let caminho = pasta.join(ARQUIVO);
    let mut aviso = None;
    match std::fs::read(&caminho) {
        Ok(dados) => {
            fechar_para_os_outros(&caminho);
            let lida = std::str::from_utf8(&dados).map_or(Lida::Estragada, sistema::ler);
            match lida {
                Lida::Chave(chave) => return (Identidade::de_bytes(chave), None),
                Lida::Antiga(chave) => {
                    // Se não der para proteger, a antiga continua valendo como estava.
                    let _ = guardar(&caminho, &chave);
                    return (Identidade::de_bytes(chave), None);
                }
                Lida::Trancada => return (Identidade::nova(), Some(AvisoDaChave::Trancada)),
                Lida::Estragada => match guardar_estragado(&caminho) {
                    Some(copia) => aviso = Some(AvisoDaChave::Trocada { copia }),
                    // Não deu nem para mudar o nome: não grava por cima.
                    None => return (Identidade::nova(), Some(AvisoDaChave::Trancada)),
                },
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return (Identidade::nova(), Some(AvisoDaChave::Trancada)),
    }
    let nova = Identidade::nova();
    let gravou = std::fs::create_dir_all(pasta)
        .map_err(|e| e.to_string())
        .and_then(|()| guardar(&caminho, &nova.para_bytes()));
    if let Err(e) = gravou {
        aviso = Some(AvisoDaChave::NaoGravou(e));
    }
    (nova, aviso)
}

#[cfg(test)]
mod testes {
    use super::*;

    fn pasta(nome: &str) -> PathBuf {
        let pasta =
            std::env::temp_dir().join(format!("stream-chave-{nome}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&pasta);
        pasta
    }

    #[test]
    fn a_mesma_identidade_volta() {
        let pasta = pasta("volta");
        let (a, aviso) = carregar(&pasta);
        assert_eq!(aviso, None);
        let (b, aviso) = carregar(&pasta);
        assert_eq!((b.publica(), aviso), (a.publica(), None));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let modo = std::fs::metadata(pasta.join(ARQUIVO))
                .unwrap()
                .permissions();
            assert_eq!(modo.mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&pasta);
    }

    #[test]
    fn arquivo_estragado_vira_copia_e_avisa() {
        let pasta = pasta("ruim");
        std::fs::create_dir_all(&pasta).unwrap();
        std::fs::write(pasta.join(ARQUIVO), b"\xff\x00lixo").unwrap();
        let (a, aviso) = carregar(&pasta);
        let Some(AvisoDaChave::Trocada { copia }) = aviso else {
            panic!("{aviso:?}");
        };
        assert_eq!(std::fs::read(copia).unwrap(), b"\xff\x00lixo");
        // A nova ficou guardada e não avisa de novo.
        let (b, aviso) = carregar(&pasta);
        assert_eq!((b.publica(), aviso), (a.publica(), None));
        let _ = std::fs::remove_dir_all(&pasta);
    }

    #[test]
    fn hex_ida_e_volta() {
        assert_eq!(de_hex_32(&hex(&[0xAB; 32])), Some([0xAB; 32]));
        assert_eq!(de_hex_32("zz"), None);
        assert_eq!(de_hex("é1"), None);
    }
}
