//! Lado de quem transmite: abre a sala do convite, mostra quem pediu para entrar (sala de
//! espera) e, para cada pessoa aceita, abre uma sessão WebRTC direta e manda o vídeo e o som.
//!
//! Três threads mexem aqui: a da tela (métodos de [`Transmissao`]), a do anfitrião (conversa
//! pela sala e cuida das sessões) e a de cada sessão, que entrega os avisos de quem assiste em
//! [`Interno::tratar_aviso`]. O anfitrião nunca espera uma sessão terminar com a lista de
//! sessões travada, porque a sessão pode estar esperando a mesma lista.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use str0m::Rtc;
use str0m::change::{SdpAnswer, SdpPendingOffer};
use str0m::media::{Direction, MediaKind, Mid};
use stream_core::bitrate_para;

use crate::avisos::{self, Acontecimento, Aviso, Participante, SituacaoDaImagem};
use crate::desenho::{Comando as Desenho, Limite, Lousa, Permissao};
use crate::encontro::convite::{Convite, hex, resumo};
use crate::encontro::cripto::{self, Efemera, b64, de_b64_32};
use crate::encontro::protocolo::{Mensagem, Recusa};
use crate::encontro::{Canal, SituacaoEncontro};
use crate::nomes::limpar_nome;
use crate::porta::Roteador;
use crate::qualidade::{Demanda, Plano, Regente, Versao, VersaoEmUso};
use crate::sessao::{
    self, Compartilhado, Entrada, EstadoSessao, Papel, Pontas, Sessao, Sockets, TAMANHO_DA_FILA,
    travar,
};
use crate::{
    Causa, CodecDeVideo, ConfigConexao, Diagnostico, ErroRede, MAX_ESPECTADORES, Pessoa, Quadro,
    Resolucao, Som,
};

/// Quanto esperar a resposta de quem foi aceito.
const PRAZO_DA_NEGOCIACAO: Duration = Duration::from_secs(60);

/// Quem pede para entrar repete o pedido a cada poucos segundos; sem notícia por este tempo,
/// desistiu.
const PRAZO_DO_PEDIDO: Duration = Duration::from_secs(25);

/// Pessoas na sala de espera ao mesmo tempo. Cada identidade ocupa um lugar só.
const MAX_PENDENTES: usize = 20;
/// Identidades recusadas lembradas até o fim da transmissão.
const MAX_RECUSADOS: usize = 500;
/// Falhas de entrada mostradas na tela.
const MAX_FALHAS: usize = 10;
/// De quanto em quanto tempo rever as versões do vídeo.
const INTERVALO_DO_PLANO: Duration = Duration::from_millis(500);
/// Número de quem transmite nos desenhos.
pub const AUTOR_ANFITRIAO: u64 = 0;

/// Uma pessoa assistindo, para mostrar na tela.
#[derive(Debug, Clone)]
pub struct Espectador {
    pub id: u64,
    pub pessoa: Pessoa,
    /// A conexão direta e cifrada já abriu.
    pub conectado: bool,
    /// Conectada, mas sem nenhum sinal há alguns segundos.
    pub sem_sinal: bool,
    pub codigo_seguranca: Option<String>,
    /// Versão do vídeo que esta pessoa recebe.
    pub versao: Option<Versao>,
    /// Banda medida até ela, em bits por segundo.
    pub banda: Option<u64>,
    /// O que ela pode fazer quando a interação está ligada.
    pub permissao: Permissao,
    pub quadros: u64,
    pub bytes: u64,
}

/// Alguém na sala de espera.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PedidoDeEntrada {
    pub id: u64,
    pub pessoa: Pessoa,
}

/// Alguém que foi aceito e não conseguiu entrar, ou caiu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FalhaDeEntrada {
    pub id: u64,
    pub pessoa: Pessoa,
    pub erro: ErroRede,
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
    falhas: Mutex<Vec<FalhaDeEntrada>>,
    acontecimentos: Mutex<VecDeque<Acontecimento>>,
    /// Pessoas aceitas que ainda estão abrindo a conexão.
    negociando: Mutex<usize>,
    situacao: Mutex<SituacaoEncontro>,
    /// O que quem assiste deve saber da imagem. Pausada também impede o envio.
    imagem: Arc<Mutex<SituacaoDaImagem>>,
    /// Resolução máxima e quadros por segundo escolhidos por quem transmite.
    video: Mutex<(Resolucao, u32)>,
    plano: Mutex<Plano>,
    replanejar: AtomicBool,
    /// Quem assiste pode apontar e desenhar (conforme a permissão de cada um).
    interacao: AtomicBool,
    lousa: Mutex<Lousa>,
}

enum Comando {
    Aceitar(u64),
    Recusar(u64),
    /// A oferta para uma pessoa aceita ficou pronta (ou falhou).
    Preparada(u64, Result<Box<Negociacao>, ErroRede>),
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
    /// Os outros já sabem que esta pessoa entrou.
    anunciada: bool,
    /// Resolução que a pessoa pediu (`None` = automático).
    pedida: Option<Resolucao>,
    permissao: Permissao,
    limite_de_desenho: Limite,
}

impl SessaoAtiva {
    fn terminou(&self) -> bool {
        travar(&self.estado).fim.is_some()
    }

    fn avisar(&self, aviso: Aviso) {
        let _ = self.fila.try_send(Entrada::Aviso(aviso));
    }
}

impl Interno {
    fn acontecer(&self, o_que: Acontecimento) {
        let mut fila = travar(&self.acontecimentos);
        if fila.len() >= 50 {
            fila.pop_front();
        }
        fila.push_back(o_que);
    }

    /// Manda um aviso a quem já está conectado, menos a `menos`.
    fn avisar_todos(&self, aviso: &Aviso, menos: Option<u64>) {
        for s in travar(&self.sessoes).iter() {
            if s.anunciada && Some(s.id) != menos && !s.terminou() {
                s.avisar(aviso.clone());
            }
        }
    }

    /// Um aviso de quem assiste, na thread da sessão dele.
    fn tratar_aviso(&self, id: u64, aviso: Aviso) {
        match aviso {
            Aviso::Resolucao { linhas } => {
                if let Some(s) = travar(&self.sessoes).iter_mut().find(|s| s.id == id) {
                    s.pedida = linhas.and_then(Resolucao::de_linhas);
                    self.replanejar.store(true, Ordering::Relaxed);
                }
            }
            Aviso::Desenho { comando, .. } => self.desenho_de(id, comando),
            // O resto só faz sentido vindo de quem transmite.
            _ => {}
        }
    }

    /// Desenho de quem assiste: só vale com a interação ligada, a imagem no ar e a permissão
    /// da pessoa. É aqui, no PC de quem transmite, que isso é decidido.
    fn desenho_de(&self, id: u64, comando: Desenho) {
        if !self.interacao.load(Ordering::Relaxed)
            || *travar(&self.imagem) != SituacaoDaImagem::Ativa
        {
            return;
        }
        let nome = {
            let mut sessoes = travar(&self.sessoes);
            let Some(s) = sessoes.iter_mut().find(|s| s.id == id && s.anunciada) else {
                return;
            };
            if s.permissao < comando.exige() || !s.limite_de_desenho.passa(Instant::now()) {
                return;
            }
            s.pessoa.nome.clone()
        };
        if let Some(comando) = comando.conferir() {
            self.desenhar(id, nome, comando);
        }
    }

    /// Aplica na lousa e repassa a todos, menos a quem desenhou.
    fn desenhar(&self, autor: u64, nome: String, comando: Desenho) {
        let pode_tudo = autor == AUTOR_ANFITRIAO;
        if travar(&self.lousa).aplicar(autor, &nome, &comando, pode_tudo) {
            let aviso = Aviso::Desenho {
                autor,
                nome,
                comando,
            };
            self.avisar_todos(&aviso, Some(autor));
        }
    }

    fn permissao_efetiva(&self, permissao: Permissao) -> Permissao {
        if self.interacao.load(Ordering::Relaxed) {
            permissao
        } else {
            Permissao::SoAssistir
        }
    }
}

impl Transmissao {
    /// Sorteia o convite, entra na sala pelo meio de encontro escolhido e começa a atender
    /// pedidos. A conexão com o servidor ou os relays abre em segundo plano
    /// (veja [`Transmissao::situacao_do_encontro`]).
    pub fn iniciar(config: ConfigConexao) -> Result<Self, ErroRede> {
        let convite = Convite::novo(&config.identidade.publica())?;
        let canal = Canal::abrir(&config.encontro, &convite.sala)?;
        let interno = Arc::new(Interno {
            parar: AtomicBool::new(false),
            pedido_chave: Arc::new(AtomicBool::new(false)),
            proximo_id: AtomicU64::new(AUTOR_ANFITRIAO + 1),
            sessoes: Mutex::new(Vec::new()),
            pedidos: Mutex::new(Vec::new()),
            falhas: Mutex::new(Vec::new()),
            acontecimentos: Mutex::new(VecDeque::new()),
            negociando: Mutex::new(0),
            situacao: Mutex::new(SituacaoEncontro::default()),
            imagem: Arc::default(),
            video: Mutex::new((Resolucao::P1080, 60)),
            plano: Mutex::new(Plano::default()),
            replanejar: AtomicBool::new(false),
            interacao: AtomicBool::new(false),
            lousa: Mutex::new(Lousa::default()),
        });
        let (comandos, recebe_comandos) = mpsc::channel();
        let roteador = config.abrir_porta.then(|| Arc::new(Roteador::procurar()));
        let mut anfitriao = Anfitriao {
            convite: convite.clone(),
            config: Arc::new(config),
            eu: hex(&cripto::aleatorio::<8>()),
            canal,
            interno: Arc::clone(&interno),
            comandos: recebe_comandos,
            para_mim: comandos.clone(),
            roteador,
            pendentes: Vec::new(),
            preparando: Vec::new(),
            negociando: Vec::new(),
            recusados: Vec::new(),
            regente: Regente::default(),
            ultimo_plano: None,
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

    /// O código de convite para mostrar e copiar, em grupos de 4 letras.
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

    /// Quem foi aceito e não conseguiu entrar, com a causa.
    pub fn falhas(&self) -> Vec<FalhaDeEntrada> {
        travar(&self.interno.falhas).clone()
    }

    /// Tira uma falha da tela.
    pub fn dispensar_falha(&self, id: u64) {
        travar(&self.interno.falhas).retain(|f| f.id != id);
    }

    /// O que aconteceu na sala desde a última chamada.
    pub fn acontecimentos(&self) -> Vec<Acontecimento> {
        travar(&self.interno.acontecimentos).drain(..).collect()
    }

    /// Deixa a pessoa entrar: a conexão direta começa a abrir.
    pub fn aceitar(&self, id: u64) {
        let _ = self.comandos.send(Comando::Aceitar(id));
    }

    /// Recusa o pedido. A pessoa vê que foi recusada e não pode pedir de novo até esta
    /// transmissão acabar.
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

    /// Quem está assistindo agora.
    pub fn espectadores(&self) -> Vec<Espectador> {
        travar(&self.interno.sessoes)
            .iter()
            .filter_map(|s| {
                let estado = travar(&s.estado);
                estado.fim.is_none().then(|| Espectador {
                    id: s.id,
                    pessoa: s.pessoa.clone(),
                    conectado: estado.conectada,
                    sem_sinal: estado.conectada
                        && estado
                            .ultimo_sinal
                            .is_some_and(|t| t.elapsed() > avisos::SEM_SINAL),
                    codigo_seguranca: estado.codigo_seguranca.clone(),
                    versao: estado.versao,
                    banda: estado.banda,
                    permissao: s.permissao,
                    quadros: estado.quadros,
                    bytes: estado.bytes,
                })
            })
            .collect()
    }

    /// Tira alguém que está assistindo.
    pub fn remover(&self, id: u64) {
        if let Some(s) = travar(&self.interno.sessoes).iter().find(|s| s.id == id) {
            let _ = s.fila.try_send(Entrada::Parar(Causa::Removido));
        }
    }

    /// Resolução máxima e quadros por segundo. Vale na hora para todos.
    pub fn definir_video(&self, maximo: Resolucao, quadros_por_segundo: u32) {
        let mut video = travar(&self.interno.video);
        if *video != (maximo, quadros_por_segundo) {
            *video = (maximo, quadros_por_segundo);
            self.interno.replanejar.store(true, Ordering::Relaxed);
        }
    }

    /// As versões do vídeo em uso: o app mantém um encoder para cada uma. Vazio enquanto
    /// ninguém conectou.
    pub fn versoes(&self) -> Vec<VersaoEmUso> {
        travar(&self.interno.plano).versoes.clone()
    }

    /// `true` uma vez depois que alguém pediu um quadro-chave (para repassar ao encoder).
    pub fn quadro_chave_pedido(&self) -> bool {
        self.interno.pedido_chave.swap(false, Ordering::Relaxed)
    }

    /// Diz a quem assiste o que acontece com a imagem. Pausada, nada mais sai deste PC, nem
    /// imagem nem som, até voltar; a conexão continua aberta.
    pub fn definir_imagem(&self, situacao: SituacaoDaImagem) {
        let antes = std::mem::replace(&mut *travar(&self.interno.imagem), situacao);
        if antes == situacao {
            return;
        }
        if antes == SituacaoDaImagem::Pausada {
            // Quem assiste recomeça de uma imagem completa.
            for s in travar(&self.interno.sessoes).iter() {
                s.perdeu_quadro.store(true, Ordering::Relaxed);
            }
            self.interno.pedido_chave.store(true, Ordering::Relaxed);
        }
        self.interno
            .avisar_todos(&Aviso::Vivo { imagem: situacao }, None);
    }

    pub fn imagem(&self) -> SituacaoDaImagem {
        *travar(&self.interno.imagem)
    }

    /// Liga ou bloqueia, na hora, os desenhos de quem assiste. Os já feitos ficam.
    pub fn definir_interacao(&self, ligada: bool) {
        self.interno.interacao.store(ligada, Ordering::Relaxed);
        for s in travar(&self.interno.sessoes).iter() {
            s.avisar(Aviso::Permissao {
                permissao: self.interno.permissao_efetiva(s.permissao),
            });
        }
    }

    pub fn interacao(&self) -> bool {
        self.interno.interacao.load(Ordering::Relaxed)
    }

    /// O que uma pessoa pode fazer enquanto a interação estiver ligada.
    pub fn definir_permissao(&self, id: u64, permissao: Permissao) {
        if let Some(s) = travar(&self.interno.sessoes)
            .iter_mut()
            .find(|s| s.id == id)
        {
            s.permissao = permissao;
            s.avisar(Aviso::Permissao {
                permissao: self.interno.permissao_efetiva(permissao),
            });
        }
    }

    /// Desenho de quem transmite: aparece para todos.
    pub fn desenhar(&self, nome: &str, comando: Desenho) {
        if let Some(comando) = comando.conferir() {
            self.interno
                .desenhar(AUTOR_ANFITRIAO, limpar_nome(nome), comando);
        }
    }

    /// O que está desenhado agora.
    pub fn lousa(&self) -> Lousa {
        let mut lousa = travar(&self.interno.lousa);
        lousa.envelhecer();
        lousa.clone()
    }
}

impl Drop for Transmissao {
    fn drop(&mut self) {
        self.interno.parar.store(true, Ordering::Relaxed);
        if let Some(t) = self.anfitriao.take() {
            let _ = t.join();
        }
        let mut sessoes = std::mem::take(&mut *travar(&self.interno.sessoes));
        for s in &sessoes {
            let _ = s.fila.try_send(Entrada::Parar(Causa::TransmissaoTerminou));
        }
        for thread in sessoes.iter_mut().filter_map(|s| s.thread.take()) {
            let _ = thread.join();
        }
    }
}

impl Emissor {
    /// Entrega o quadro a cada sessão que recebe a versão dele, sem esperar (chamado pela
    /// thread do encoder).
    pub fn enviar(&self, quadro: &Quadro) {
        if self.pausado() {
            return;
        }
        for s in travar(&self.0.sessoes).iter() {
            if travar(&s.estado).versao == Some(quadro.versao) {
                sessao::entregar(&s.fila, &s.perdeu_quadro, quadro.clone());
            }
        }
    }

    /// Entrega um pacote de som a cada sessão, sem esperar (chamado pela thread do som).
    pub fn enviar_som(&self, som: &Som) {
        if self.pausado() {
            return;
        }
        for s in travar(&self.0.sessoes).iter() {
            sessao::entregar_som(&s.fila, som.clone());
        }
    }

    fn pausado(&self) -> bool {
        *travar(&self.0.imagem) == SituacaoDaImagem::Pausada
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

/// Alguém aceito, enquanto os sockets, o STUN e o roteador respondem em outra thread.
struct Preparando {
    id: u64,
    de: String,
    pessoa: Pessoa,
}

/// Alguém aceito, esperando a resposta SDP.
struct Negociacao {
    id: u64,
    de: String,
    pessoa: Pessoa,
    rtc: Rtc,
    sockets: Sockets,
    diagnostico: Diagnostico,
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
    config: Arc<ConfigConexao>,
    /// Número deste lado na sala.
    eu: String,
    canal: Canal,
    interno: Arc<Interno>,
    comandos: Receiver<Comando>,
    /// Para as threads de preparo devolverem o resultado.
    para_mim: Sender<Comando>,
    roteador: Option<Arc<Roteador>>,
    pendentes: Vec<Pendente>,
    preparando: Vec<Preparando>,
    negociando: Vec<Negociacao>,
    /// Identidades recusadas: a pessoa não volta com outro número nem outro nome.
    recusados: Vec<[u8; 32]>,
    regente: Regente,
    ultimo_plano: Option<Instant>,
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
                    Ok(Comando::Recusar(id)) => self.recusar(id),
                    Ok(Comando::Preparada(id, resultado)) => self.preparada(id, resultado),
                    Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
                }
            }
            self.limpar_vencidos();
            self.cuidar_das_sessoes();
            self.planejar();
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

    fn responder_recusa(&self, para: String, motivo: Recusa) {
        self.enviar(&Mensagem::Recusado {
            de: self.eu.clone(),
            para,
            motivo,
        });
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
        *travar(&self.interno.negociando) = self.negociando.len() + self.preparando.len();
    }

    fn limpar_vencidos(&mut self) {
        self.pendentes
            .retain(|p| p.ultimo_contato.elapsed() < PRAZO_DO_PEDIDO);
        let mut i = 0;
        while i < self.negociando.len() {
            if self.negociando[i].inicio.elapsed() < PRAZO_DA_NEGOCIACAO {
                i += 1;
                continue;
            }
            // Foi aceita, mas a resposta não chegou: quem transmite precisa saber.
            let n = self.negociando.remove(i);
            self.falhar(n.id, n.pessoa, Causa::RespostaPerdida.into());
        }
    }

    fn falhar(&self, id: u64, pessoa: Pessoa, erro: ErroRede) {
        let mut falhas = travar(&self.interno.falhas);
        // Uma linha por pessoa: a mais nova.
        falhas.retain(|f| f.pessoa.identidade != pessoa.identidade);
        if falhas.len() >= MAX_FALHAS {
            falhas.remove(0);
        }
        falhas.push(FalhaDeEntrada { id, pessoa, erro });
    }

    /// Vê quem acabou de conectar e quem saiu, e conta aos outros.
    fn cuidar_das_sessoes(&mut self) {
        let mut entraram = Vec::new();
        let mut sairam = Vec::new();
        {
            let mut sessoes = travar(&self.interno.sessoes);
            let mut i = 0;
            while i < sessoes.len() {
                if sessoes[i].terminou() {
                    sairam.push(sessoes.remove(i));
                    continue;
                }
                let s = &mut sessoes[i];
                if !s.anunciada && travar(&s.estado).conectada {
                    s.anunciada = true;
                    entraram.push((s.id, s.pessoa.clone()));
                }
                i += 1;
            }
        }
        if entraram.is_empty() && sairam.is_empty() {
            return;
        }
        self.interno.replanejar.store(true, Ordering::Relaxed);
        for (id, pessoa) in entraram {
            travar(&self.interno.falhas).retain(|f| f.pessoa.identidade != pessoa.identidade);
            self.interno
                .acontecer(Acontecimento::Entrou(pessoa.nome.clone()));
            let aviso = Aviso::Entrou { nome: pessoa.nome };
            self.interno.avisar_todos(&aviso, Some(id));
            self.receber_bem(id);
        }
        for mut s in sairam {
            // Já terminou: não espera nada, só recolhe a thread.
            if let Some(thread) = s.thread.take() {
                let _ = thread.join();
            }
            if s.anunciada {
                self.interno
                    .acontecer(Acontecimento::Saiu(s.pessoa.nome.clone()));
                let nome = s.pessoa.nome.clone();
                self.interno.avisar_todos(&Aviso::Saiu { nome }, None);
            }
            let fim = travar(&s.estado).fim.clone();
            if let Some(erro) = fim.filter(|e| !e.causa.e_fim_normal()) {
                self.falhar(s.id, s.pessoa, erro);
            }
        }
        self.contar_quem_assiste();
    }

    /// Manda a quem acabou de entrar o que ele perdeu.
    fn receber_bem(&self, id: u64) {
        let desenhos = travar(&self.interno.lousa).refazer();
        let imagem = *travar(&self.interno.imagem);
        let sessoes = travar(&self.interno.sessoes);
        let Some(s) = sessoes.iter().find(|s| s.id == id) else {
            return;
        };
        s.avisar(Aviso::Vivo { imagem });
        s.avisar(Aviso::Permissao {
            permissao: self.interno.permissao_efetiva(s.permissao),
        });
        for (autor, comando) in desenhos {
            s.avisar(Aviso::Desenho {
                autor,
                nome: String::new(),
                comando,
            });
        }
    }

    fn contar_quem_assiste(&self) {
        let sessoes = travar(&self.interno.sessoes);
        let lista: Vec<Participante> = sessoes
            .iter()
            .filter(|s| s.anunciada)
            .map(|s| Participante {
                id: s.id,
                nome: s.pessoa.nome.clone(),
                resumo: s.pessoa.resumo.clone(),
            })
            .collect();
        for s in sessoes.iter().filter(|s| s.anunciada) {
            s.avisar(Aviso::Pessoas {
                voce: s.id,
                lista: lista.clone(),
            });
        }
    }

    /// Revê que versões do vídeo existem e quem recebe qual.
    fn planejar(&mut self) {
        let mudou = self.interno.replanejar.swap(false, Ordering::Relaxed);
        if !mudou
            && self
                .ultimo_plano
                .is_some_and(|t| t.elapsed() < INTERVALO_DO_PLANO)
        {
            return;
        }
        self.ultimo_plano = Some(Instant::now());
        let (maximo, fps) = *travar(&self.interno.video);
        let sessoes = travar(&self.interno.sessoes);
        let demandas: Vec<Demanda> = sessoes
            .iter()
            .filter_map(|s| {
                let estado = travar(&s.estado);
                (s.anunciada && estado.fim.is_none() && !estado.codecs.is_empty()).then(|| {
                    Demanda {
                        id: s.id,
                        codecs: estado.codecs.clone(),
                        pedida: s.pedida,
                        banda: estado.banda,
                    }
                })
            })
            .collect();
        let plano = self
            .regente
            .planejar(Instant::now(), &demandas, maximo, fps);
        for entrega in &plano.entregas {
            let Some(s) = sessoes.iter().find(|s| s.id == entrega.id) else {
                continue;
            };
            let resolucao = entrega.versao.resolucao;
            // A medição procura até um degrau acima do que a pessoa recebe, sem passar do teto.
            let teto = s.pedida.unwrap_or(maximo).min(maximo);
            let (l, a) = resolucao.maior().unwrap_or(resolucao).min(teto).caixa();
            let desejada = u64::from(bitrate_para(l, a, fps)) * 13 / 10;
            let (mudou, novo_maximo) = {
                let mut estado = travar(&s.estado);
                estado.banda_desejada = desejada;
                (
                    estado.versao.replace(entrega.versao) != Some(entrega.versao),
                    estado.maximo_avisado.replace(maximo) != Some(maximo),
                )
            };
            if mudou {
                self.interno.pedido_chave.store(true, Ordering::Relaxed);
            }
            if mudou || novo_maximo {
                s.avisar(Aviso::Versao {
                    linhas: resolucao.linhas(),
                    limitada: entrega.limitada && s.pedida.is_some(),
                    maximo: Some(maximo.linhas()),
                });
            }
        }
        drop(sessoes);
        *travar(&self.interno.plano) = plano;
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
                diagnostico,
                ..
            } => self.resposta(&de, &efemera_do_aceito, &resposta, diagnostico, identidade),
            Mensagem::Saiu { de, .. } => self.saiu(&de, identidade),
            _ => {}
        }
    }

    fn pedido(&mut self, de: String, nome: String, efemera: String, identidade: [u8; 32]) {
        // Os números da sala têm 16 letras; qualquer outra coisa não veio do app.
        if de.len() > 32 {
            return;
        }
        if self.recusados.contains(&identidade) {
            self.responder_recusa(de, Recusa::Recusado);
            return;
        }
        if travar(&self.interno.sessoes)
            .iter()
            .any(|s| s.de == de && !s.terminou())
            || self.preparando.iter().any(|p| p.de == de)
        {
            return;
        }
        if let Some(n) = self.negociando.iter().find(|n| n.de == de) {
            if n.pessoa.identidade == identidade {
                self.canal.enviar(&n.aceito);
            }
            return;
        }
        let Some(efemera) = de_b64_32(&efemera) else {
            return;
        };
        let posicao = self
            .pendentes
            .iter()
            .position(|p| p.pessoa.identidade == identidade);
        match posicao {
            Some(i) => {
                let p = &mut self.pendentes[i];
                // A mesma pessoa abriu o app de novo: fica no mesmo lugar da fila.
                p.ultimo_contato = Instant::now();
                p.pessoa.nome = limpar_nome(&nome);
                p.de = de.clone();
                p.efemera = efemera;
            }
            None if self.pendentes.len() >= MAX_PENDENTES
                || self.pendentes.iter().any(|p| p.de == de) =>
            {
                return;
            }
            None => {
                let pessoa = Pessoa {
                    nome: limpar_nome(&nome),
                    identidade,
                    resumo: resumo(&identidade),
                };
                self.interno
                    .acontecer(Acontecimento::Pedido(Some(pessoa.nome.clone())));
                self.interno.avisar_todos(&Aviso::Pedido, None);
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

    fn recusar(&mut self, id: u64) {
        let Some(posicao) = self.pendentes.iter().position(|p| p.id == id) else {
            return;
        };
        let p = self.pendentes.remove(posicao);
        if self.recusados.len() < MAX_RECUSADOS {
            self.recusados.push(p.pessoa.identidade);
        }
        self.responder_recusa(p.de, Recusa::Recusado);
        self.publicar();
    }

    fn aceitar(&mut self, id: u64) {
        let Some(posicao) = self.pendentes.iter().position(|p| p.id == id) else {
            return;
        };
        let p = self.pendentes.remove(posicao);
        let ativas = travar(&self.interno.sessoes)
            .iter()
            .filter(|s| !s.terminou())
            .count();
        if ativas + self.negociando.len() + self.preparando.len() >= MAX_ESPECTADORES {
            self.responder_recusa(p.de, Recusa::Cheia);
            self.publicar();
            return;
        }
        self.preparando.push(Preparando {
            id: p.id,
            de: p.de.clone(),
            pessoa: p.pessoa.clone(),
        });
        // DNS, STUN e roteador podem levar segundos: esta thread segue atendendo os outros.
        let config = Arc::clone(&self.config);
        let convite = self.convite.clone();
        let eu = self.eu.clone();
        let roteador = self.roteador.clone();
        let volta = self.para_mim.clone();
        let iniciou = thread::Builder::new()
            .name("preparar".into())
            .spawn(move || {
                let id = p.id;
                let oferta = preparar_oferta(&config, &convite, &eu, roteador.as_deref(), p);
                let _ = volta.send(Comando::Preparada(id, oferta.map(Box::new)));
            });
        if let Err(e) = iniciou {
            self.preparada(id, Err(e.into()));
        }
        self.publicar();
    }

    fn preparada(&mut self, id: u64, resultado: Result<Box<Negociacao>, ErroRede>) {
        let Some(posicao) = self.preparando.iter().position(|p| p.id == id) else {
            return; // a pessoa desistiu enquanto isso
        };
        let p = self.preparando.remove(posicao);
        match resultado {
            Ok(negociacao) => {
                self.canal.enviar(&negociacao.aceito);
                self.negociando.push(*negociacao);
            }
            Err(erro) => {
                self.responder_recusa(p.de, Recusa::Erro);
                self.falhar(id, p.pessoa, erro);
            }
        }
        self.publicar();
    }

    fn resposta(
        &mut self,
        de: &str,
        efemera_do_aceito: &str,
        resposta: &str,
        diagnostico: Option<String>,
        identidade: [u8; 32],
    ) {
        let Some(posicao) = self.negociando.iter().position(|n| {
            n.de == de
                && n.pessoa.identidade == identidade
                && de_b64_32(efemera_do_aceito) == Some(n.efemera.publica)
        }) else {
            return;
        };
        let chave = &self.negociando[posicao].chave;
        let Ok(sdp) = chave.decifrar(resposta) else {
            return;
        };
        let outro_diagnostico = diagnostico.and_then(|d| ler_diagnostico(chave, &d));
        let Ok(resposta) = SdpAnswer::from_sdp_string(&sdp) else {
            return;
        };
        let mut n = self.negociando.remove(posicao);
        if let Err(e) = n.rtc.sdp_api().accept_answer(n.pendente, resposta) {
            self.falhar(n.id, n.pessoa, ErroRede::interno(e.to_string()));
            return;
        }
        let estado: Compartilhado = Arc::new(Mutex::new(EstadoSessao::default()));
        let perdeu_quadro = Arc::new(AtomicBool::new(false));
        let papel = Papel::Transmite {
            pedido_chave: Arc::clone(&self.interno.pedido_chave),
            perdeu_quadro: Arc::clone(&perdeu_quadro),
            imagem: Arc::clone(&self.interno.imagem),
        };
        let pontas = Pontas {
            minha_identidade: self.config.identidade.publica(),
            outra_identidade: identidade,
            meu_diagnostico: n.diagnostico,
            outro_diagnostico,
        };
        let interno = Arc::clone(&self.interno);
        let id = n.id;
        let sessao = Sessao::nova(
            n.rtc,
            n.sockets,
            papel,
            pontas,
            Arc::clone(&estado),
            Box::new(move |aviso| interno.tratar_aviso(id, aviso)),
        )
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
            anunciada: false,
            pedida: None,
            permissao: Permissao::default(),
            limite_de_desenho: Limite::novo(60.0, 120.0),
        });
        self.publicar();
    }

    fn saiu(&mut self, de: &str, identidade: [u8; 32]) {
        self.pendentes
            .retain(|p| !(p.de == de && p.pessoa.identidade == identidade));
        self.preparando
            .retain(|p| !(p.de == de && p.pessoa.identidade == identidade));
        self.negociando
            .retain(|n| !(n.de == de && n.pessoa.identidade == identidade));
        for s in travar(&self.interno.sessoes).iter() {
            if s.de == de && s.pessoa.identidade == identidade {
                let _ = s.fila.try_send(Entrada::Parar(Causa::PessoaSaiu));
            }
        }
        self.publicar();
    }
}

/// O diagnóstico da outra ponta, se abrir e fizer sentido.
pub fn ler_diagnostico(chave: &cripto::ChaveDoPar, cifrado: &str) -> Option<Diagnostico> {
    serde_json::from_str(&chave.decifrar(cifrado).ok()?).ok()
}

/// O diagnóstico deste PC, cifrado para a outra ponta.
pub fn cifrar_diagnostico(chave: &cripto::ChaveDoPar, d: &Diagnostico) -> Option<String> {
    Some(chave.cifrar(&serde_json::to_string(d).ok()?))
}

/// Abre os sockets (com STUN e roteador), monta a oferta e a cifra só para a pessoa aceita.
fn preparar_oferta(
    config: &ConfigConexao,
    convite: &Convite,
    eu: &str,
    roteador: Option<&Roteador>,
    p: Pendente,
) -> Result<Negociacao, ErroRede> {
    let codecs: Vec<CodecDeVideo> = config.codecs();
    let mut rtc = sessao::nova_rtc(&codecs);
    let (fila, recebe) = mpsc::sync_channel(TAMANHO_DA_FILA);
    let (sockets, diagnostico) = Sockets::abrir(&mut rtc, &fila, config.usar_stun, roteador)?;
    let mut mudanca = rtc.sdp_api();
    let mid = mudanca.add_media(MediaKind::Video, Direction::SendOnly, None, None, None);
    let mid_som = mudanca.add_media(MediaKind::Audio, Direction::SendOnly, None, None, None);
    mudanca.add_channel(avisos::CANAL.into());
    let (oferta, pendente) = mudanca
        .apply()
        .ok_or_else(|| ErroRede::interno("não deu para montar a oferta"))?;
    let efemera = Efemera::nova();
    let chave = efemera.chave_do_par(&p.efemera, &convite.sala)?;
    let aceito = Mensagem::Aceito {
        de: eu.to_string(),
        para: p.de.clone(),
        nome: limpar_nome(&config.nome),
        efemera: b64(&efemera.publica),
        efemera_do_pedido: b64(&p.efemera),
        oferta: chave.cifrar(&oferta.to_sdp_string()),
        diagnostico: cifrar_diagnostico(&chave, &diagnostico),
    };
    let aceito = cripto::selar(
        &convite.chave,
        &convite.sala,
        &config.identidade,
        &aceito.json(),
    );
    Ok(Negociacao {
        id: p.id,
        de: p.de,
        pessoa: p.pessoa,
        rtc,
        sockets,
        diagnostico,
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
