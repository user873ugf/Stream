//! Encontro (rendezvous): como quem assiste acha quem transmite sem saber o IP dele.
//!
//! Os dois lados entram numa "sala" tirada do código de convite e trocam mensagens cifradas
//! por um meio que não precisa ser confiável. Há dois meios, escolhidos nas configurações:
//!
//! - [`Encontro::Servidor`]: um servidor de encontro (`stream-signal`, deste repositório),
//!   o padrão ou um próprio. Simples e rápido; precisa de alguém hospedando.
//! - [`Encontro::Nostr`]: relays Nostr públicos, sem servidor do Stream. Cada mensagem vai
//!   para vários relays de uma vez; basta um deles funcionar para os dois lados se acharem.
//!
//! Nos dois, o meio só repassa bytes cifrados com a chave do convite: não sabe quem é quem,
//! não vê endereços de rede e não consegue forjar mensagens. O vídeo nunca passa por ele.

pub mod convite;
pub mod cripto;
mod nostr;
pub mod protocolo;
mod servidor;
mod ws;

use std::collections::VecDeque;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::ErroRede;
use crate::sessao::travar;
pub use ws::EstadoLink;

/// Relays Nostr usados quando o usuário não escolhe outros.
pub const RELAYS_PADRAO: &[&str] = &[
    "wss://relay.damus.io",
    "wss://nos.lol",
    "wss://relay.primal.net",
    "wss://nostr.mom",
];

/// Servidor de encontro padrão do Stream. Vazio enquanto não houver um servidor público
/// hospedado: nesse caso a tela pede o endereço de um servidor próprio.
pub const SERVIDOR_PADRAO: &str = "";

/// Porta padrão do `stream-signal`.
pub const PORTA_DO_SERVIDOR: u16 = 47900;

/// Por onde os dois lados se encontram.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Encontro {
    /// Servidor de encontro (`stream-signal`): `ws://host:porta`, `wss://host` ou só `host:porta`.
    Servidor { endereco: String },
    /// Relays Nostr públicos (descentralizado).
    Nostr { relays: Vec<String> },
}

impl Encontro {
    /// Descentralizado, com os relays padrão.
    pub fn nostr_padrao() -> Self {
        Encontro::Nostr {
            relays: RELAYS_PADRAO.iter().map(|r| r.to_string()).collect(),
        }
    }

    /// Nome curto para a tela.
    pub fn descricao(&self) -> String {
        match self {
            Encontro::Servidor { endereco } => format!("servidor {}", endereco.trim()),
            Encontro::Nostr { relays } => {
                format!("descentralizado (Nostr, {} relays)", relays.len())
            }
        }
    }
}

/// Situação da conexão com o meio de encontro, para a tela.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SituacaoEncontro {
    /// Conexões abertas (servidor: 0 ou 1; Nostr: quantos relays).
    pub conectados: usize,
    pub total: usize,
    /// Último erro, se nenhuma conexão estiver aberta.
    pub erro: Option<String>,
}

/// Função que manda bytes para a sala pelo meio escolhido.
type Enviar = Box<dyn Fn(&[u8]) + Send>;

/// O que cada meio devolve ao abrir: como enviar e a situação de cada conexão.
type Abertura = (Enviar, Vec<ws::Estado>);

/// Canal de mensagens da sala: envia para todos e recebe dos outros. Fecha ao ser descartado
/// (depois de mandar o que já estava na fila).
pub struct Canal {
    enviar: Enviar,
    entrada: Receiver<Vec<u8>>,
    estados: Vec<ws::Estado>,
    parar: Arc<AtomicBool>,
    /// Resumo das últimas mensagens recebidas: a mesma mensagem chega por vários relays.
    vistas: VecDeque<u64>,
}

impl Canal {
    /// Entra na sala pelo meio escolhido. As conexões abrem em segundo plano.
    pub fn abrir(encontro: &Encontro, sala: &str) -> Result<Self, ErroRede> {
        let (para_canal, entrada) = mpsc::channel();
        let parar = Arc::new(AtomicBool::new(false));
        let (enviar, estados) = match encontro {
            Encontro::Servidor { endereco } => {
                servidor::abrir(endereco, sala, para_canal, Arc::clone(&parar))?
            }
            Encontro::Nostr { relays } => {
                nostr::abrir(relays, sala, para_canal, Arc::clone(&parar))?
            }
        };
        Ok(Self {
            enviar,
            entrada,
            estados,
            parar,
            vistas: VecDeque::new(),
        })
    }

    /// Manda uma mensagem (já cifrada) para a sala, sem esperar.
    pub fn enviar(&self, dados: &[u8]) {
        (self.enviar)(dados);
    }

    /// Próxima mensagem dos outros, esperando no máximo `prazo`.
    pub fn receber(&mut self, prazo: Duration) -> Option<Vec<u8>> {
        let mut prazo = prazo;
        loop {
            let inicio = std::time::Instant::now();
            let dados = match self.entrada.recv_timeout(prazo) {
                Ok(d) => d,
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return None,
            };
            let mut hash = DefaultHasher::new();
            dados.hash(&mut hash);
            let resumo = hash.finish();
            if !self.vistas.contains(&resumo) {
                self.vistas.push_back(resumo);
                if self.vistas.len() > 512 {
                    self.vistas.pop_front();
                }
                return Some(dados);
            }
            prazo = prazo.saturating_sub(inicio.elapsed());
        }
    }

    pub fn situacao(&self) -> SituacaoEncontro {
        let estados: Vec<EstadoLink> = self.estados.iter().map(|e| travar(e).clone()).collect();
        let conectados = estados
            .iter()
            .filter(|e| **e == EstadoLink::Conectado)
            .count();
        let erro = if conectados == 0 {
            estados.iter().find_map(|e| match e {
                EstadoLink::Erro(e) => Some(e.clone()),
                _ => None,
            })
        } else {
            None
        };
        SituacaoEncontro {
            conectados,
            total: estados.len(),
            erro,
        }
    }
}

impl Drop for Canal {
    fn drop(&mut self) {
        // As threads terminam sozinhas quando a fila de saída (dentro de `enviar`) fecha;
        // `parar` acorda as que estão esperando para reconectar.
        self.parar.store(true, Ordering::Relaxed);
    }
}

/// Fila de saída de uma conexão e a thread que a mantém.
fn nova_conexao(
    url: String,
    ao_conectar: impl Fn() -> Vec<String> + Send + 'static,
    ao_receber: impl FnMut(&str) + Send + 'static,
    parar: Arc<AtomicBool>,
) -> Result<(Sender<String>, ws::Estado), ErroRede> {
    let (saida, fila) = mpsc::channel();
    let estado: ws::Estado = Arc::new(Mutex::new(EstadoLink::Conectando));
    let estado_t = Arc::clone(&estado);
    std::thread::Builder::new()
        .name("encontro".into())
        .spawn(move || ws::manter(url, fila, ao_conectar, ao_receber, estado_t, parar))?;
    Ok((saida, estado))
}
