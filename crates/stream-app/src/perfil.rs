//! Perfil de quem usa o app, guardado no PC: configurações, identidade e pessoas conhecidas.
//!
//! Fica na pasta de configurações do sistema (no Windows, `%APPDATA%\Stream`):
//! - `configuracoes.json`: nome, modo de encontro, servidor próprio, relays e STUN;
//! - `identidade.chave`: a chave secreta da identidade (nunca sai do PC);
//! - `conhecidos.json`: pessoas já aceitas ou já assistidas (nome e identidade pública).

use std::path::{Path, PathBuf};

use crate::chave::{self, AvisoDaChave};
use crate::sons::Sons;
use crate::textos::{Idioma, T, t, tf};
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

/// Onde fica a lista do que transmitir.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LugarDaLista {
    Esquerda,
    Direita,
    Topo,
    Menu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LugarDasPessoas {
    Esquerda,
    Direita,
    Baixo,
}

/// Como as partes da tela Transmitir se arrumam.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Organizacao {
    pub lista: LugarDaLista,
    pub opcoes_embaixo: bool,
    pub pessoas: LugarDasPessoas,
    pub com_icones: bool,
}

impl Default for Organizacao {
    fn default() -> Self {
        Self::PRONTAS[0]
    }
}

impl Organizacao {
    const fn nova(lista: LugarDaLista, opcoes_embaixo: bool, pessoas: LugarDasPessoas) -> Self {
        Self {
            lista,
            opcoes_embaixo,
            pessoas,
            com_icones: true,
        }
    }

    /// Padrão, Espelhado, Lista no topo e Foco no vídeo.
    pub const PRONTAS: [Self; 4] = [
        Self::nova(LugarDaLista::Esquerda, false, LugarDasPessoas::Direita),
        Self::nova(LugarDaLista::Direita, false, LugarDasPessoas::Esquerda),
        Self::nova(LugarDaLista::Topo, true, LugarDasPessoas::Direita),
        Self::nova(LugarDaLista::Menu, true, LugarDasPessoas::Baixo),
    ];
}

/// Canto da tela onde um overlay fica.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Canto {
    CimaEsquerda,
    CimaMeio,
    CimaDireita,
    BaixoEsquerda,
    BaixoMeio,
    BaixoDireita,
}

/// Aparência de um overlay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Overlay {
    pub ligado: bool,
    pub canto: Canto,
    /// Tamanho das letras, em pontos (10 a 32).
    pub tamanho: u8,
    /// Opacidade do fundo, em %.
    pub opacidade: u8,
    /// `#rrggbb`; vazio segue o tema.
    pub cor_do_texto: String,
    pub cor_do_fundo: String,
    /// Família da letra; vazio segue o tema.
    pub fonte: String,
    /// Segundos na tela depois de cada mudança; 0 é sempre visível.
    pub segundos: u8,
}

impl Default for Overlay {
    fn default() -> Self {
        Self {
            ligado: false,
            canto: Canto::CimaEsquerda,
            tamanho: 14,
            opacidade: 75,
            cor_do_texto: String::new(),
            cor_do_fundo: String::new(),
            fonte: String::new(),
            segundos: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Overlays {
    pub ligados: bool,
    pub quem: Overlay,
    pub avisos: Overlay,
    pub estado: Overlay,
    /// Atalho para esconder todos (Ctrl+Shift+O).
    pub atalho: bool,
}

impl Default for Overlays {
    fn default() -> Self {
        let ligado = Overlay {
            ligado: true,
            ..Overlay::default()
        };
        Self {
            ligados: false,
            quem: ligado.clone(),
            avisos: Overlay {
                canto: Canto::BaixoDireita,
                segundos: 5,
                ..ligado.clone()
            },
            estado: Overlay {
                canto: Canto::CimaDireita,
                ..ligado
            },
            atalho: true,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CorDoIcone {
    /// Acompanha a barra do sistema.
    #[default]
    Automatica,
    Branca,
    Preta,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Configuracoes {
    /// Nome mostrado para a outra ponta.
    pub nome: String,
    /// `None`: o do sistema.
    pub idioma: Option<Idioma>,
    /// Tema em uso: o nome de um pronto ou `meu:` e o nome do arquivo.
    pub tema: String,
    pub organizacao: Organizacao,
    pub sons: Sons,
    pub overlays: Overlays,
    pub modo: Modo,
    pub servidor_proprio: String,
    pub relays: Vec<String>,
    pub usar_stun: bool,
    /// Pedir ao roteador para abrir uma porta (UPnP, NAT-PMP ou PCP) durante a transmissão.
    pub abrir_porta: bool,
    /// Mostrar uma prévia só para quem transmite antes de trocar o que está no ar.
    pub previa_privada: bool,
    /// Já contou que o X deixa a transmissão no ícone da barra.
    pub avisou_do_icone: bool,
    /// Ganho do som enviado, em % (100 a 500).
    pub ganho_do_som: u16,
    /// Volume de quem assiste, em % (0 a 500).
    pub volume_ao_assistir: u16,
    /// Esconder a janela do Stream de qualquer captura de tela (desta e de outros programas).
    pub esconder_da_captura: bool,
    /// Deixar o Windows desenhar a borda amarela em volta do que está sendo transmitido.
    pub mostrar_borda: bool,
    /// Cor do ícone na barra de tarefas e perto do relógio.
    pub cor_do_icone: CorDoIcone,
}

impl Default for Configuracoes {
    fn default() -> Self {
        let nome = std::env::var("USERNAME")
            .or_else(|_| std::env::var("USER"))
            .unwrap_or_default();
        Self {
            nome,
            idioma: None,
            tema: "escuro".into(),
            organizacao: Organizacao::default(),
            sons: Sons::default(),
            overlays: Overlays::default(),
            modo: Modo::Descentralizado,
            servidor_proprio: String::new(),
            relays: RELAYS_PADRAO.iter().map(|r| r.to_string()).collect(),
            usar_stun: true,
            abrir_porta: true,
            previa_privada: true,
            avisou_do_icone: false,
            ganho_do_som: 100,
            volume_ao_assistir: 100,
            esconder_da_captura: true,
            mostrar_borda: true,
            cor_do_icone: CorDoIcone::default(),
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
            Modo::Descentralizado => t(T::ModoDescentralizado).into(),
            Modo::ServidorPadrao => t(T::ModoPadrao).into(),
            Modo::ServidorProprio => match self.servidor_proprio.trim() {
                "" => t(T::ModoProprio).into(),
                endereco => format!("{} ({endereco})", t(T::ModoProprio)),
            },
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
    /// Problema com a chave da identidade.
    pub aviso_da_chave: Option<AvisoDaChave>,
    /// Problema ao ler ou gravar os outros arquivos.
    pub aviso: Option<AvisoDoPerfil>,
}

/// O que deu errado com os arquivos do perfil.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AvisoDoPerfil {
    SemPasta,
    NaoGravou {
        arquivo: String,
        erro: String,
    },
    /// O arquivo não abriu e ganhou outro nome; vale o padrão.
    Estragado {
        arquivo: String,
    },
}

impl AvisoDoPerfil {
    pub fn texto(&self) -> String {
        match self {
            AvisoDoPerfil::SemPasta => t(T::PerfilSemPasta).into(),
            AvisoDoPerfil::NaoGravou { arquivo, erro } => {
                tf(T::PerfilNaoGravou, &[("arquivo", arquivo), ("erro", erro)])
            }
            AvisoDoPerfil::Estragado { arquivo } => tf(T::PerfilEstragado, &[("arquivo", arquivo)]),
        }
    }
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

/// Lê um arquivo do perfil. O que não abre ganha outro nome, para não ser apagado por cima.
fn ler<V: Default + for<'a> Deserialize<'a>>(
    pasta: &Path,
    nome: &str,
    aviso: &mut Option<AvisoDoPerfil>,
) -> V {
    let caminho = pasta.join(nome);
    let Ok(dados) = std::fs::read(&caminho) else {
        return V::default();
    };
    serde_json::from_slice(&dados).unwrap_or_else(|_| {
        chave::guardar_estragado(&caminho);
        *aviso = Some(AvisoDoPerfil::Estragado {
            arquivo: nome.into(),
        });
        V::default()
    })
}

impl Perfil {
    /// Lê o perfil do PC; o que faltar é criado (a identidade, na primeira vez).
    pub fn carregar() -> Self {
        let Some(pasta) = pasta() else {
            return Self {
                configuracoes: Configuracoes::default(),
                identidade: Identidade::nova(),
                conhecidos: Vec::new(),
                aviso_da_chave: None,
                aviso: Some(AvisoDoPerfil::SemPasta),
            };
        };
        let mut aviso = None;
        let mut configuracoes: Configuracoes = ler(&pasta, "configuracoes.json", &mut aviso);
        configuracoes.nome = stream_net::limpar_nome(&configuracoes.nome);
        let conhecidos = ler(&pasta, "conhecidos.json", &mut aviso);
        let (identidade, aviso_da_chave) = chave::carregar(&pasta);
        Self {
            configuracoes,
            identidade,
            conhecidos,
            aviso_da_chave,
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
        // Os testes não mexem no perfil de verdade.
        if cfg!(test) {
            return;
        }
        let Some(pasta) = pasta() else {
            return;
        };
        let resultado = std::fs::create_dir_all(&pasta)
            .and_then(|()| chave::gravar(&pasta.join(nome), texto.as_bytes(), true));
        if let Err(e) = resultado {
            self.aviso = Some(AvisoDoPerfil::NaoGravou {
                arquivo: nome.into(),
                erro: e.to_string(),
            });
        }
    }

    /// O que os dois lados da rede precisam para conectar.
    pub fn conexao(&self) -> ConfigConexao {
        ConfigConexao {
            encontro: self.configuracoes.encontro(),
            identidade: self.identidade.clone(),
            nome: self.configuracoes.nome.clone(),
            usar_stun: self.configuracoes.usar_stun,
            abrir_porta: self.configuracoes.abrir_porta,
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
            .any(|c| stream_net::mesmo_nome(&c.nome, &pessoa.nome))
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

/// O que contar sobre a chave da identidade.
pub fn aviso_da_chave(aviso: &AvisoDaChave) -> String {
    match aviso {
        AvisoDaChave::Trocada { copia } => tf(T::ChaveTrocada, &[("arquivo", &copia.display())]),
        AvisoDaChave::Trancada => t(T::ChaveTrancada).into(),
        AvisoDaChave::NaoGravou(erro) => tf(T::ChaveNaoGravou, &[("erro", erro)]),
    }
}

/// Texto curto sobre a pessoa: "já conhecido", "primeira vez"...
pub fn texto_do_reconhecimento(r: &Reconhecimento, nome_atual: &str) -> String {
    match r {
        Reconhecimento::Conhecido { nome_salvo } if nome_salvo == nome_atual => {
            t(T::JaConhecido).into()
        }
        Reconhecimento::Conhecido { nome_salvo } => tf(T::JaConhecidoComo, &[("nome", nome_salvo)]),
        Reconhecimento::Novo => t(T::PrimeiraVez).into(),
        Reconhecimento::NomeDeOutro => t(T::NomeDeOutro).into(),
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
            aviso_da_chave: None,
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
    fn configuracoes_antigas_ou_incompletas_viram_padrao() {
        let c: Configuracoes = serde_json::from_str("{\"nome\":\"Ana\"}").unwrap();
        assert_eq!(c.nome, "Ana");
        assert_eq!(c.modo, Modo::Descentralizado);
        assert!(c.usar_stun);
        assert!(!c.relays.is_empty());
    }
}
