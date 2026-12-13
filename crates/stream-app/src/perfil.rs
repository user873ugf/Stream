//! Perfil de quem usa o app, guardado no PC: configurações, identidade e pessoas conhecidas.
//!
//! Fica na pasta de configurações do sistema (no Windows, `%APPDATA%\Stream`):
//! - `configuracoes.json`: nome, modo de encontro, servidor próprio, relays e STUN;
//! - `identidade.chave`: a chave secreta da identidade (nunca sai do PC);
//! - `conhecidos.json`: pessoas já aceitas ou já assistidas (nome e identidade pública).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use stream_net::{ConfigConexao, Encontro, Identidade, Pessoa, RELAYS_PADRAO, SERVIDOR_PADRAO};

/// Como achar a outra ponta (escolhido nas Configurações).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Modo {
    /// Relays Nostr públicos, sem servidor do Stream.
    Descentralizado,
    /// Servidor de encontro padrão do Stream.
    ServidorPadrao,
    /// Servidor de encontro de quem usa o app (endereço em `servidor_proprio`).
    ServidorProprio,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Configuracoes {
    /// Nome mostrado para a outra ponta.
    pub nome: String,
    pub modo: Modo,
    pub servidor_proprio: String,
    pub relays: Vec<String>,
    pub usar_stun: bool,
    /// Ganho do som enviado, em % (100 a 500).
    pub ganho_do_som: u16,
    /// Volume de quem assiste, em % (0 a 500).
    pub volume_ao_assistir: u16,
    /// Esconder a janela do Stream de qualquer captura de tela (desta e de outros programas).
    pub esconder_da_captura: bool,
    /// Deixar o Windows desenhar a borda amarela em volta do que está sendo transmitido.
    pub mostrar_borda: bool,
}

impl Default for Configuracoes {
    fn default() -> Self {
        let nome = std::env::var("USERNAME")
            .or_else(|_| std::env::var("USER"))
            .unwrap_or_default();
        Self {
            nome,
            modo: Modo::Descentralizado,
            servidor_proprio: String::new(),
            relays: RELAYS_PADRAO.iter().map(|r| r.to_string()).collect(),
            usar_stun: true,
            ganho_do_som: 100,
            volume_ao_assistir: 100,
            esconder_da_captura: true,
            mostrar_borda: true,
        }
    }
}

impl Configuracoes {
    pub fn encontro(&self) -> Encontro {
        match self.modo {
            Modo::Descentralizado => Encontro::Nostr {
                relays: self.relays.clone(),
            },
            Modo::ServidorPadrao => Encontro::Servidor {
                endereco: SERVIDOR_PADRAO.into(),
            },
            Modo::ServidorProprio => Encontro::Servidor {
                endereco: self.servidor_proprio.clone(),
            },
        }
    }

    /// Nome do modo para a tela.
    pub fn descricao_do_modo(&self) -> String {
        match self.modo {
            Modo::Descentralizado => "descentralizado (Nostr)".into(),
            Modo::ServidorPadrao => "servidor padrão do Stream".into(),
            Modo::ServidorProprio if self.servidor_proprio.trim().is_empty() => {
                "servidor próprio (sem endereço)".into()
            }
            Modo::ServidorProprio => format!("servidor {}", self.servidor_proprio.trim()),
        }
    }
}

/// Uma pessoa lembrada: o nome com que apareceu e a identidade.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conhecido {
    pub nome: String,
    /// Chave pública da identidade, em hexadecimal.
    pub identidade: String,
    pub resumo: String,
}

/// O que o app sabe de alguém que apareceu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reconhecimento {
    /// Mesma identidade de antes (o nome salvo pode ser outro).
    Conhecido { nome_salvo: String },
    /// Primeira vez.
    Novo,
    /// Usa o nome de um conhecido, mas com outra identidade: pode ser alguém se passando
    /// por ele (ou a pessoa reinstalou o app).
    NomeDeOutro,
}

pub struct Perfil {
    pub configuracoes: Configuracoes,
    pub identidade: Identidade,
    pub conhecidos: Vec<Conhecido>,
    /// Problema ao ler ou gravar os arquivos (mostrado nas Configurações).
    pub aviso: Option<String>,
}

/// Pasta do Stream nas configurações do usuário (no Windows, `%APPDATA%\\Stream`).
pub fn pasta() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    };
    base.map(|b| b.join("Stream"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn de_hex_32(texto: &str) -> Option<[u8; 32]> {
    let texto = texto.trim();
    if texto.len() != 64 {
        return None;
    }
    let mut bytes = [0u8; 32];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = u8::from_str_radix(texto.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(bytes)
}

impl Perfil {
    /// Lê o perfil do PC; o que faltar é criado (a identidade, na primeira vez).
    pub fn carregar() -> Self {
        let Some(pasta) = pasta() else {
            return Self {
                configuracoes: Configuracoes::default(),
                identidade: Identidade::nova(),
                conhecidos: Vec::new(),
                aviso: Some("não achei a pasta de configurações; nada será guardado".into()),
            };
        };
        let mut aviso = None;
        let configuracoes = std::fs::read_to_string(pasta.join("configuracoes.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let conhecidos = std::fs::read_to_string(pasta.join("conhecidos.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let arquivo = pasta.join("identidade.chave");
        let identidade = match std::fs::read_to_string(&arquivo)
            .ok()
            .and_then(|t| de_hex_32(&t))
        {
            Some(bytes) => Identidade::de_bytes(bytes),
            None => {
                let nova = Identidade::nova();
                let gravou = std::fs::create_dir_all(&pasta)
                    .and_then(|()| std::fs::write(&arquivo, hex(&nova.para_bytes())));
                if let Err(e) = gravou {
                    aviso = Some(format!("não deu para guardar a identidade: {e}"));
                }
                nova
            }
        };
        Self {
            configuracoes,
            identidade,
            conhecidos,
            aviso,
        }
    }

    pub fn salvar_configuracoes(&mut self) {
        let texto = serde_json::to_string_pretty(&self.configuracoes).unwrap_or_default();
        self.gravar("configuracoes.json", &texto);
    }

    fn salvar_conhecidos(&mut self) {
        let texto = serde_json::to_string_pretty(&self.conhecidos).unwrap_or_default();
        self.gravar("conhecidos.json", &texto);
    }

    fn gravar(&mut self, nome: &str, texto: &str) {
        let Some(pasta) = pasta() else {
            return;
        };
        let resultado =
            std::fs::create_dir_all(&pasta).and_then(|()| std::fs::write(pasta.join(nome), texto));
        self.aviso = resultado
            .err()
            .map(|e| format!("não deu para guardar {nome}: {e}"));
    }

    /// O que os dois lados da rede precisam para conectar.
    pub fn conexao(&self) -> ConfigConexao {
        ConfigConexao {
            encontro: self.configuracoes.encontro(),
            identidade: self.identidade.clone(),
            nome: self.configuracoes.nome.clone(),
            usar_stun: self.configuracoes.usar_stun,
            // Cada tela preenche: codificar (transmitir) ou decodificar (assistir).
            codecs: Vec::new(),
        }
    }

    pub fn reconhecer(&self, pessoa: &Pessoa) -> Reconhecimento {
        let identidade = hex(&pessoa.identidade);
        if let Some(c) = self.conhecidos.iter().find(|c| c.identidade == identidade) {
            return Reconhecimento::Conhecido {
                nome_salvo: c.nome.clone(),
            };
        }
        if self
            .conhecidos
            .iter()
            .any(|c| c.nome.eq_ignore_ascii_case(&pessoa.nome))
        {
            Reconhecimento::NomeDeOutro
        } else {
            Reconhecimento::Novo
        }
    }

    /// Guarda a pessoa (ou atualiza o nome dela).
    pub fn lembrar(&mut self, pessoa: &Pessoa) {
        let identidade = hex(&pessoa.identidade);
        match self
            .conhecidos
            .iter_mut()
            .find(|c| c.identidade == identidade)
        {
            Some(c) if c.nome == pessoa.nome => return,
            Some(c) => c.nome = pessoa.nome.clone(),
            None => self.conhecidos.push(Conhecido {
                nome: pessoa.nome.clone(),
                identidade,
                resumo: pessoa.resumo.clone(),
            }),
        }
        self.salvar_conhecidos();
    }

    pub fn esquecer(&mut self, identidade: &str) {
        self.conhecidos.retain(|c| c.identidade != identidade);
        self.salvar_conhecidos();
    }
}

/// Texto curto sobre a pessoa: "conhecida", "primeira vez"...
pub fn texto_do_reconhecimento(r: &Reconhecimento, nome_atual: &str) -> String {
    match r {
        Reconhecimento::Conhecido { nome_salvo } if nome_salvo == nome_atual => {
            "já conhecida".into()
        }
        Reconhecimento::Conhecido { nome_salvo } => {
            format!("já conhecida, antes como \"{nome_salvo}\"")
        }
        Reconhecimento::Novo => "primeira vez".into(),
        Reconhecimento::NomeDeOutro => {
            "⚠ mesmo nome de alguém conhecido, mas outra identidade: confirme com a pessoa".into()
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn pessoa(nome: &str, identidade: [u8; 32]) -> Pessoa {
        Pessoa {
            nome: nome.into(),
            identidade,
            resumo: "x".into(),
        }
    }

    #[test]
    fn reconhece_por_identidade_e_desconfia_do_nome() {
        let mut perfil = Perfil {
            configuracoes: Configuracoes::default(),
            identidade: Identidade::nova(),
            conhecidos: vec![Conhecido {
                nome: "Ana".into(),
                identidade: hex(&[1; 32]),
                resumo: "x".into(),
            }],
            aviso: None,
        };
        assert!(matches!(
            perfil.reconhecer(&pessoa("Ana", [1; 32])),
            Reconhecimento::Conhecido { .. }
        ));
        assert_eq!(
            perfil.reconhecer(&pessoa("ana", [2; 32])),
            Reconhecimento::NomeDeOutro
        );
        assert_eq!(
            perfil.reconhecer(&pessoa("Bia", [3; 32])),
            Reconhecimento::Novo
        );
        // Sem gravar no disco do teste: só confere a lista em memória.
        perfil.conhecidos.push(Conhecido {
            nome: "Bia".into(),
            identidade: hex(&[3; 32]),
            resumo: "y".into(),
        });
        assert!(matches!(
            perfil.reconhecer(&pessoa("Bia", [3; 32])),
            Reconhecimento::Conhecido { .. }
        ));
    }

    #[test]
    fn hex_ida_e_volta() {
        let bytes = [0xABu8; 32];
        assert_eq!(de_hex_32(&hex(&bytes)), Some(bytes));
        assert_eq!(de_hex_32("zz"), None);
    }

    #[test]
    fn configuracoes_antigas_ou_incompletas_viram_padrao() {
        let c: Configuracoes = serde_json::from_str("{\"nome\":\"Ana\"}").unwrap();
        assert_eq!(c.nome, "Ana");
        assert_eq!(c.modo, Modo::Descentralizado);
        assert!(c.usar_stun);
        assert!(!c.relays.is_empty());
    }
}
