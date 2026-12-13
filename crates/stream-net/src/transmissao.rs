//! Lado de quem transmite: abre a sala do convite, mostra quem pediu para entrar (sala de
//! espera) e, para cada pessoa aceita, abre uma sessão WebRTC direta e manda o vídeo e o som.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use str0m::Rtc;
use str0m::change::{SdpAnswer, SdpPendingOffer};
use str0m::media::{Direction, MediaKind, Mid};

use crate::encontro::convite::{Convite, hex, resumo};
use crate::encontro::cripto::{self, Efemera, b64, de_b64_32};
use crate::encontro::protocolo::{Mensagem, limpar_nome};
use crate::encontro::{Canal, SituacaoEncontro};
use crate::sessao::{
    self, Compartilhado, Entrada, EstadoSessao, Papel, Sessao, Sockets, TAMANHO_DA_FILA, travar,
};
use crate::{CodecDeVideo, ConfigConexao, ErroRede, MAX_ESPECTADORES, Pessoa, Quadro, Som};

/// Quanto esperar a resposta de quem foi aceito.
const PRAZO_DA_NEGOCIACAO: Duration = Duration::from_secs(60);

/// Quem pede para entrar repete o pedido a cada poucos segundos; sem notícia por este tempo,
/// desistiu.
const PRAZO_DO_PEDIDO: Duration = Duration::from_secs(25);

/// Uma pessoa assistindo, para mostrar na tela.
#[derive(Debug, Clone)]
pub struct Espectador {
    pub id: u64,
    pub pessoa: Pessoa,
    /// A conexão direta e cifrada já abriu.
    pub conectado: bool,
    pub codigo_seguranca: Option<String>,
    /// Codec de vídeo negociado com esta pessoa.
    pub codec: Option<CodecDeVideo>,
    pub quadros: u64,
    pub bytes: u64,
}

/// Alguém na sala de espera.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PedidoDeEntrada {
    pub id: u64,
    pub pessoa: Pessoa,
}

/// Transmissão aberta: aceita até [`MAX_ESPECTADORES`] pessoas. Fecha tudo ao ser descartada.
pub struct Transmissao {
    convite: Convite,
    interno: Arc<Interno>,
    comandos: Sender<Comando>,
    anfitriao: Option<JoinHandle<()>>,
}

/// Envia os quadros do encoder para todas as sessões. Pode ser clonado e levado para a
/// thread do encoder.
#[derive(Clone)]
pub struct Emissor(Arc<Interno>);

struct Interno {
    parar: AtomicBool,
    /// Alguém precisa de um quadro-chave; a interface repassa ao encoder.
    pedido_chave: Arc<AtomicBool>,
    proximo_id: AtomicU64,
    sessoes: Mutex<Vec<SessaoAtiva>>,
    pedidos: Mutex<Vec<PedidoDeEntrada>>,
    /// Pessoas aceitas que ainda estão abrindo a conexão.
    negociando: Mutex<usize>,
    situacao: Mutex<SituacaoEncontro>,
}

enum Comando {
    Aceitar(u64),
    Recusar(u64),
}

struct SessaoAtiva {
    id: u64,
    /// Número de quem assiste na sala.
    de: String,
    pessoa: Pessoa,
    fila: SyncSender<Entrada>,
    perdeu_quadro: Arc<AtomicBool>,
    estado: Compartilhado,
    thread: Option<JoinHandle<()>>,
}

impl SessaoAtiva {
    fn encerrar(&mut self, motivo: &str) {
        let _ = self.fila.try_send(Entrada::Parar(motivo.into()));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    fn terminou(&self) -> bool {
        travar(&self.estado).fim.is_some()
    }
}

impl Transmissao {
    /// Sorteia o convite, entra na sala pelo meio de encontro escolhido e começa a atender
    /// pedidos. A conexão com o servidor ou os relays abre em segundo plano
    /// (veja [`Transmissao::situacao_do_encontro`]).
    pub fn iniciar(config: ConfigConexao) -> Result<Self, ErroRede> {
        let convite = Convite::novo()?;
        let canal = Canal::abrir(&config.encontro, &convite.sala)?;
        let interno = Arc::new(Interno {
            parar: AtomicBool::new(false),
            pedido_chave: Arc::new(AtomicBool::new(false)),
            proximo_id: AtomicU64::new(1),
            sessoes: Mutex::new(Vec::new()),
            pedidos: Mutex::new(Vec::new()),
            negociando: Mutex::new(0),
            situacao: Mutex::new(SituacaoEncontro::default()),
        });
        let (comandos, recebe_comandos) = mpsc::channel();
        let mut anfitriao = Anfitriao {
            convite: convite.clone(),
            config,
            eu: hex(&cripto::aleatorio::<8>()),
            canal,
            interno: Arc::clone(&interno),
            comandos: recebe_comandos,
            pendentes: Vec::new(),
            negociando: Vec::new(),
            recusados: Vec::new(),
        };
        let thread = thread::Builder::new()
            .name("anfitriao".into())
            .spawn(move || anfitriao.rodar())?;
        Ok(Self {
            convite,
            interno,
            comandos,
            anfitriao: Some(thread),
        })
    }

    /// O código de convite para mostrar e copiar (`k7m2-q9xa-4rtz-p8wd`).
    pub fn convite(&self) -> String {
        self.convite.para_mostrar()
    }

    /// Conexão com o servidor ou os relays.
    pub fn situacao_do_encontro(&self) -> SituacaoEncontro {
        travar(&self.interno.situacao).clone()
    }

    /// Quem está na sala de espera.
    pub fn pedidos(&self) -> Vec<PedidoDeEntrada> {
        travar(&self.interno.pedidos).clone()
    }

    /// Deixa a pessoa entrar: a conexão direta começa a abrir.
    pub fn aceitar(&self, id: u64) {
        let _ = self.comandos.send(Comando::Aceitar(id));
    }

    /// Recusa o pedido (a pessoa vê que foi recusada).
    pub fn recusar(&self, id: u64) {
        let _ = self.comandos.send(Comando::Recusar(id));
    }

    /// Há lugar para mais alguém (contando quem está assistindo e quem está entrando).
    pub fn tem_lugar(&self) -> bool {
        self.ocupados() < MAX_ESPECTADORES
    }

    fn ocupados(&self) -> usize {
        let ativas = travar(&self.interno.sessoes)
            .iter()
            .filter(|s| !s.terminou())
            .count();
        ativas + *travar(&self.interno.negociando)
    }

    pub fn emissor(&self) -> Emissor {
        Emissor(Arc::clone(&self.interno))
    }

    /// Quem está assistindo agora. Também tira da lista quem já saiu.
    pub fn espectadores(&self) -> Vec<Espectador> {
        let mut sessoes = travar(&self.interno.sessoes);
        sessoes.retain_mut(|s| {
            if s.terminou() {
                s.encerrar("");
                false
            } else {
                true
            }
        });
        sessoes
            .iter()
            .map(|s| {
                let estado = travar(&s.estado).clone();
                Espectador {
                    id: s.id,
                    pessoa: s.pessoa.clone(),
                    conectado: estado.conectada,
                    codigo_seguranca: estado.codigo_seguranca,
                    codec: estado.codec,
                    quadros: estado.quadros,
                    bytes: estado.bytes,
                }
            })
            .collect()
    }

    /// Tira alguém que está assistindo.
    pub fn remover(&self, id: u64) {
        let mut sessoes = travar(&self.interno.sessoes);
        if let Some(s) = sessoes.iter_mut().find(|s| s.id == id) {
            let _ = s.fila.try_send(Entrada::Parar(
                "quem transmite tirou você da transmissão".into(),
            ));
        }
    }

    /// Codecs que as sessões abertas negociaram, do melhor para o pior: o app mantém um encoder
    /// para cada um. Vazio enquanto ninguém conectou.
    pub fn codecs_em_uso(&self) -> Vec<CodecDeVideo> {
        self.emissor().codecs_em_uso()
    }

    /// `true` uma vez depois que alguém pediu um quadro-chave (para repassar ao encoder).
    pub fn quadro_chave_pedido(&self) -> bool {
        self.interno.pedido_chave.swap(false, Ordering::Relaxed)
    }
}

impl Drop for Transmissao {
    fn drop(&mut self) {
        self.interno.parar.store(true, Ordering::Relaxed);
        if let Some(t) = self.anfitriao.take() {
            let _ = t.join();
        }
        let mut sessoes = std::mem::take(&mut *travar(&self.interno.sessoes));
        for sessao in &mut sessoes {
            sessao.encerrar("a transmissão terminou");
        }
    }
}

impl Emissor {
    /// Entrega o quadro a cada sessão que usa o codec dele, sem esperar (chamado pela thread
    /// do encoder).
    pub fn enviar(&self, quadro: &Quadro) {
        let sessoes = travar(&self.0.sessoes);
        for s in sessoes.iter() {
            if travar(&s.estado).codec == Some(quadro.codec) {
                sessao::entregar(&s.fila, &s.perdeu_quadro, quadro.clone());
            }
        }
    }

    /// Ver [`Transmissao::codecs_em_uso`].
    pub fn codecs_em_uso(&self) -> Vec<CodecDeVideo> {
        let usados: Vec<CodecDeVideo> = travar(&self.0.sessoes)
            .iter()
            .filter_map(|s| {
                let estado = travar(&s.estado);
                if estado.fim.is_none() {
                    estado.codec
                } else {
                    None
                }
            })
            .collect();
        CodecDeVideo::ordenar(&usados)
    }

    /// Entrega um pacote de som a cada sessão, sem esperar (chamado pela thread do som).
    pub fn enviar_som(&self, som: &Som) {
        let sessoes = travar(&self.0.sessoes);
        for s in sessoes.iter() {
            sessao::entregar_som(&s.fila, som.clone());
        }
    }

    /// Há alguém conectado (para não gastar tempo copiando quadros à toa).
    pub fn tem_espectadores(&self) -> bool {
        !travar(&self.0.sessoes).is_empty()
    }
}

/// Alguém na sala de espera (visto pela thread do anfitrião).
struct Pendente {
    id: u64,
    de: String,
    pessoa: Pessoa,
    efemera: [u8; 32],
    ultimo_contato: Instant,
}

/// Alguém aceito, esperando a resposta SDP.
struct Negociacao {
    id: u64,
    de: String,
    pessoa: Pessoa,
    rtc: Rtc,
    sockets: Sockets,
    fila: SyncSender<Entrada>,
    recebe: Receiver<Entrada>,
    pendente: SdpPendingOffer,
    mid: Mid,
    mid_som: Mid,
    efemera: Efemera,
    chave: cripto::ChaveDoPar,
    /// O aceite já selado, para mandar de novo se o pedido se repetir.
    aceito: Vec<u8>,
    inicio: Instant,
}

/// Thread que conversa pela sala: atende pedidos, aceita, recusa e abre as sessões.
struct Anfitriao {
    convite: Convite,
    config: ConfigConexao,
    /// Número deste lado na sala.
    eu: String,
    canal: Canal,
    interno: Arc<Interno>,
    comandos: Receiver<Comando>,
    pendentes: Vec<Pendente>,
    negociando: Vec<Negociacao>,
    /// Quem foi recusado (número na sala e motivo), para responder de novo.
    recusados: Vec<(String, String)>,
}

impl Anfitriao {
    fn rodar(&mut self) {
        while !self.interno.parar.load(Ordering::Relaxed) {
            if let Some(envelope) = self.canal.receber(Duration::from_millis(100)) {
                self.tratar(&envelope);
            }
            loop {
                match self.comandos.try_recv() {
                    Ok(Comando::Aceitar(id)) => self.aceitar(id),
                    Ok(Comando::Recusar(id)) => {
                        self.recusar(id, "quem transmite recusou o seu pedido")
                    }
                    Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
                }
            }
            self.limpar_vencidos();
            self.publicar();
        }
        let encerrada = Mensagem::Encerrada {
            de: self.eu.clone(),
        };
        self.enviar(&encerrada);
        // Descartar o canal manda o que ficou na fila (o aviso acima) e fecha as conexões.
    }

    fn enviar(&self, mensagem: &Mensagem) -> Vec<u8> {
        let envelope = cripto::selar(
            &self.convite.chave,
            &self.convite.sala,
            &self.config.identidade,
            &mensagem.json(),
        );
        self.canal.enviar(&envelope);
        envelope
    }

    /// Atualiza o que a tela lê.
    fn publicar(&self) {
        *travar(&self.interno.situacao) = self.canal.situacao();
        *travar(&self.interno.pedidos) = self
            .pendentes
            .iter()
            .map(|p| PedidoDeEntrada {
                id: p.id,
                pessoa: p.pessoa.clone(),
            })
            .collect();
        *travar(&self.interno.negociando) = self.negociando.len();
    }

    fn limpar_vencidos(&mut self) {
        self.pendentes
            .retain(|p| p.ultimo_contato.elapsed() < PRAZO_DO_PEDIDO);
        self.negociando
            .retain(|n| n.inicio.elapsed() < PRAZO_DA_NEGOCIACAO);
    }

    fn tratar(&mut self, envelope: &[u8]) {
        let Some((corpo, identidade)) =
            cripto::abrir(&self.convite.chave, &self.convite.sala, envelope)
        else {
            return;
        };
        let Some(mensagem) = Mensagem::ler(&corpo) else {
            return;
        };
        if mensagem.para().is_some_and(|p| p != self.eu) {
            return;
        }
        match mensagem {
            Mensagem::Pedido { de, nome, efemera } => self.pedido(de, nome, efemera, identidade),
            Mensagem::Resposta {
                de,
                efemera_do_aceito,
                resposta,
                ..
            } => self.resposta(&de, &efemera_do_aceito, &resposta, identidade),
            Mensagem::Saiu { de, .. } => self.saiu(&de, identidade),
            _ => {}
        }
    }

    fn pedido(&mut self, de: String, nome: String, efemera: String, identidade: [u8; 32]) {
        if travar(&self.interno.sessoes)
            .iter()
            .any(|s| s.de == de && !s.terminou())
        {
            return;
        }
        if let Some(n) = self.negociando.iter().find(|n| n.de == de) {
            if n.pessoa.identidade == identidade {
                self.canal.enviar(&n.aceito);
            }
            return;
        }
        if let Some((_, motivo)) = self.recusados.iter().find(|(d, _)| *d == de) {
            let recusado = Mensagem::Recusado {
                de: self.eu.clone(),
                para: de,
                motivo: motivo.clone(),
            };
            self.enviar(&recusado);
            return;
        }
        let Some(efemera) = de_b64_32(&efemera) else {
            return;
        };
        match self.pendentes.iter_mut().find(|p| p.de == de) {
            Some(p) if p.pessoa.identidade == identidade => p.ultimo_contato = Instant::now(),
            Some(_) => return,
            None => {
                let pessoa = Pessoa {
                    nome: limpar_nome(&nome),
                    identidade,
                    resumo: resumo(&identidade),
                };
                self.pendentes.push(Pendente {
                    id: self.interno.proximo_id.fetch_add(1, Ordering::Relaxed),
                    de: de.clone(),
                    pessoa,
                    efemera,
                    ultimo_contato: Instant::now(),
                });
            }
        }
        let na_fila = Mensagem::NaFila {
            de: self.eu.clone(),
            para: de,
            nome: limpar_nome(&self.config.nome),
        };
        self.enviar(&na_fila);
    }

    fn recusar(&mut self, id: u64, motivo: &str) {
        let Some(posicao) = self.pendentes.iter().position(|p| p.id == id) else {
            return;
        };
        let p = self.pendentes.remove(posicao);
        self.recusados.push((p.de.clone(), motivo.to_string()));
        let recusado = Mensagem::Recusado {
            de: self.eu.clone(),
            para: p.de,
            motivo: motivo.to_string(),
        };
        self.enviar(&recusado);
        self.publicar();
    }

    fn aceitar(&mut self, id: u64) {
        let ativas = travar(&self.interno.sessoes)
            .iter()
            .filter(|s| !s.terminou())
            .count();
        if ativas + self.negociando.len() >= MAX_ESPECTADORES {
            self.recusar(
                id,
                &format!("a transmissão já tem {MAX_ESPECTADORES} pessoas assistindo"),
            );
            return;
        }
        let Some(posicao) = self.pendentes.iter().position(|p| p.id == id) else {
            return;
        };
        let p = self.pendentes.remove(posicao);
        match self.preparar_oferta(&p) {
            Ok(negociacao) => {
                self.canal.enviar(&negociacao.aceito);
                self.negociando.push(negociacao);
            }
            Err(e) => {
                let recusado = Mensagem::Recusado {
                    de: self.eu.clone(),
                    para: p.de,
                    motivo: format!("erro em quem transmite: {e}"),
                };
                self.enviar(&recusado);
            }
        }
        self.publicar();
    }

    /// Abre os sockets (com STUN), monta a oferta e a cifra só para a pessoa aceita.
    fn preparar_oferta(&self, p: &Pendente) -> Result<Negociacao, ErroRede> {
        let mut rtc = sessao::nova_rtc(&self.config.codecs());
        let (fila, recebe) = mpsc::sync_channel(TAMANHO_DA_FILA);
        let sockets = Sockets::abrir(&mut rtc, &fila, self.config.usar_stun)?;
        let mut mudanca = rtc.sdp_api();
        let mid = mudanca.add_media(MediaKind::Video, Direction::SendOnly, None, None, None);
        let mid_som = mudanca.add_media(MediaKind::Audio, Direction::SendOnly, None, None, None);
        let (oferta, pendente) = mudanca
            .apply()
            .ok_or_else(|| ErroRede("não deu para montar a oferta".into()))?;
        let efemera = Efemera::nova();
        let chave = efemera.chave_do_par(&p.efemera, &self.convite.sala)?;
        let aceito = Mensagem::Aceito {
            de: self.eu.clone(),
            para: p.de.clone(),
            nome: limpar_nome(&self.config.nome),
            efemera: b64(&efemera.publica),
            efemera_do_pedido: b64(&p.efemera),
            oferta: chave.cifrar(&oferta.to_sdp_string()),
        };
        let aceito = cripto::selar(
            &self.convite.chave,
            &self.convite.sala,
            &self.config.identidade,
            &aceito.json(),
        );
        Ok(Negociacao {
            id: p.id,
            de: p.de.clone(),
            pessoa: p.pessoa.clone(),
            rtc,
            sockets,
            fila,
            recebe,
            pendente,
            mid,
            mid_som,
            efemera,
            chave,
            aceito,
            inicio: Instant::now(),
        })
    }

    fn resposta(
        &mut self,
        de: &str,
        efemera_do_aceito: &str,
        resposta: &str,
        identidade: [u8; 32],
    ) {
        let Some(posicao) = self.negociando.iter().position(|n| {
            n.de == de
                && n.pessoa.identidade == identidade
                && de_b64_32(efemera_do_aceito) == Some(n.efemera.publica)
        }) else {
            return;
        };
        let Ok(sdp) = self.negociando[posicao].chave.decifrar(resposta) else {
            return;
        };
        let Ok(resposta) = SdpAnswer::from_sdp_string(&sdp) else {
            return;
        };
        let mut n = self.negociando.remove(posicao);
        if n.rtc.sdp_api().accept_answer(n.pendente, resposta).is_err() {
            return;
        }
        let estado = Arc::new(Mutex::new(EstadoSessao::default()));
        let perdeu_quadro = Arc::new(AtomicBool::new(false));
        let papel = Papel::Transmite {
            pedido_chave: Arc::clone(&self.interno.pedido_chave),
            perdeu_quadro: Arc::clone(&perdeu_quadro),
        };
        let sessao = Sessao::nova(n.rtc, n.sockets, papel, Arc::clone(&estado))
            .com_midias_de_envio(n.mid, n.mid_som);
        let recebe = n.recebe;
        let Ok(thread) = thread::Builder::new()
            .name("sessao".into())
            .spawn(move || sessao.rodar(recebe))
        else {
            return;
        };
        travar(&self.interno.sessoes).push(SessaoAtiva {
            id: n.id,
            de: n.de,
            pessoa: n.pessoa,
            fila: n.fila,
            perdeu_quadro,
            estado,
            thread: Some(thread),
        });
        self.publicar();
    }

    fn saiu(&mut self, de: &str, identidade: [u8; 32]) {
        self.pendentes
            .retain(|p| !(p.de == de && p.pessoa.identidade == identidade));
        self.negociando
            .retain(|n| !(n.de == de && n.pessoa.identidade == identidade));
        for s in travar(&self.interno.sessoes).iter() {
            if s.de == de && s.pessoa.identidade == identidade {
                let _ = s.fila.try_send(Entrada::Parar("a pessoa saiu".into()));
            }
        }
        self.publicar();
    }
}
