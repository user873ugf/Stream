//! Lado de quem assiste: entra na sala do convite, pede para entrar, espera a aprovação e
//! recebe o vídeo e o som pela conexão direta.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use str0m::change::SdpOffer;

use crate::avisos::{self, Acontecimento, Aviso, Participante, SituacaoDaImagem};
use crate::desenho::{Comando, Lousa, Permissao};
use crate::encontro::convite::{Convite, hex, resumo};
use crate::encontro::cripto::{self, Efemera, b64, de_b64_32};
use crate::encontro::protocolo::{Mensagem, Recusa};
use crate::encontro::{Canal, SituacaoEncontro};
use crate::nomes::limpar_nome;
use crate::porta::Roteador;
use crate::sessao::{
    self, Compartilhado, Entrada, EstadoSessao, Papel, Pontas, Sessao, Sockets, TAMANHO_DA_FILA,
    travar,
};
use crate::transmissao::{AUTOR_ANFITRIAO, cifrar_diagnostico, ler_diagnostico};
use crate::{Causa, CodecDeVideo, ConfigConexao, ErroRede, Pessoa, Resolucao};

/// De quanto em quanto tempo repetir o pedido (e a resposta) enquanto não há notícia.
const REPETIR: Duration = Duration::from_secs(4);

/// Sem nenhuma resposta de quem transmite por este tempo, desiste.
const PRAZO_SEM_RESPOSTA: Duration = Duration::from_secs(45);

/// Um quadro de vídeo recebido, na ordem em que chegou (H.264 e HEVC em Annex B, AV1 em OBUs).
pub struct QuadroRecebido {
    /// Codec negociado com quem transmite.
    pub codec: CodecDeVideo,
    pub dados: Arc<[u8]>,
    /// `false` se faltou pacote antes dele: a imagem pode sair quebrada até o próximo
    /// quadro-chave (que já foi pedido).
    pub contiguo: bool,
    /// Momento do quadro no relógio de quem transmite (100 ns), na mesma escala do som.
    pub tempo_100ns: i64,
    /// Quando o primeiro pacote do quadro chegou a este PC.
    pub chegada: Instant,
}

/// Um pacote de som Opus recebido (20 ms).
pub struct SomRecebido {
    pub dados: Arc<[u8]>,
    /// Momento do som no relógio de quem transmite (100 ns), na mesma escala do vídeo.
    pub tempo_100ns: i64,
    /// Quando o pacote chegou a este PC.
    pub chegada: Instant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FaseRecepcao {
    /// Entrando na sala e procurando quem transmite.
    Procurando,
    /// Quem transmite recebeu o pedido e ainda não aprovou.
    Esperando,
    /// Aprovado: abrindo a conexão direta.
    Conectando,
    /// Conexão direta e cifrada aberta.
    Conectada,
    /// Acabou, com a causa.
    Encerrada(ErroRede),
}

#[derive(Debug, Clone)]
pub struct EstadoRecepcao {
    pub fase: FaseRecepcao,
    /// Quem transmite (nome e identidade), quando já respondeu.
    pub anfitriao: Option<Pessoa>,
    pub encontro: SituacaoEncontro,
    pub codigo_seguranca: Option<String>,
    /// Codec do vídeo que está chegando.
    pub codec: Option<CodecDeVideo>,
    /// O que quem transmite disse da imagem (ativa, pausada, parada).
    pub imagem: SituacaoDaImagem,
    /// Conectada, mas sem nenhum sinal de quem transmite há alguns segundos.
    pub sem_sinal: bool,
    /// Resolução que está vindo e se é menor que a pedida por falta de versão livre.
    pub resolucao: Option<Resolucao>,
    pub limitada: bool,
    /// Maior resolução que quem transmite oferece.
    pub maximo: Option<Resolucao>,
    /// O que esta pessoa pode desenhar agora.
    pub permissao: Permissao,
    /// Todos os que estão assistindo, e o número desta pessoa na lista.
    pub pessoas: Vec<Participante>,
    pub voce: u64,
    pub quadros: u64,
    pub bytes: u64,
}

/// Conexão com uma transmissão. Fecha ao ser descartada.
pub struct Recepcao {
    estado: Compartilhado,
    info: Arc<Mutex<Info>>,
    controle: Arc<Mutex<Controle>>,
    thread: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct Info {
    fase: Option<FaseRecepcao>,
    anfitriao: Option<Pessoa>,
    encontro: SituacaoEncontro,
    imagem: SituacaoDaImagem,
    resolucao: Option<Resolucao>,
    limitada: bool,
    maximo: Option<Resolucao>,
    permissao: Permissao,
    pessoas: Vec<Participante>,
    voce: u64,
    lousa: Lousa,
    acontecimentos: VecDeque<Acontecimento>,
}

impl Info {
    fn acontecer(&mut self, o_que: Acontecimento) {
        if self.acontecimentos.len() >= 50 {
            self.acontecimentos.pop_front();
        }
        self.acontecimentos.push_back(o_que);
    }

    /// Um aviso de quem transmite, na thread da sessão.
    fn tratar_aviso(&mut self, aviso: Aviso) {
        match aviso {
            Aviso::Vivo { imagem } => self.imagem = imagem,
            Aviso::Pessoas { voce, lista } => {
                self.voce = voce;
                self.pessoas = lista
                    .into_iter()
                    .take(crate::MAX_ESPECTADORES)
                    .map(|p| Participante {
                        id: p.id,
                        nome: limpar_nome(&p.nome),
                        resumo: p.resumo.chars().take(9).collect(),
                    })
                    .collect();
            }
            Aviso::Entrou { nome } => self.acontecer(Acontecimento::Entrou(limpar_nome(&nome))),
            Aviso::Saiu { nome } => self.acontecer(Acontecimento::Saiu(limpar_nome(&nome))),
            Aviso::Pedido => self.acontecer(Acontecimento::Pedido(None)),
            Aviso::Versao {
                linhas,
                limitada,
                maximo,
            } => {
                self.maximo = maximo.and_then(Resolucao::de_linhas);
                self.resolucao = Resolucao::de_linhas(linhas);
                self.limitada = limitada;
            }
            Aviso::Permissao { permissao } => self.permissao = permissao,
            Aviso::Desenho {
                autor,
                nome,
                comando,
            } => {
                if let Some(comando) = comando.conferir() {
                    let nome = limpar_nome(&nome);
                    self.lousa
                        .aplicar(autor, &nome, &comando, autor == AUTOR_ANFITRIAO);
                }
            }
            // Só quem assiste manda a escolha; o fim é tratado pela sessão.
            Aviso::Resolucao { .. } | Aviso::Fim { .. } => {}
        }
    }
}

#[derive(Default)]
struct Controle {
    fila: Option<SyncSender<Entrada>>,
    /// Pediram para sair.
    cancelada: bool,
}

impl Recepcao {
    /// Começa a conectar em segundo plano. Só falha na hora se o convite for inválido; o resto
    /// aparece em [`Recepcao::estado`]. `ao_receber` roda na thread da rede para cada quadro.
    pub fn conectar(
        convite: &str,
        config: ConfigConexao,
        ao_receber: Box<dyn FnMut(QuadroRecebido) + Send>,
    ) -> Result<Self, ErroRede> {
        Self::conectar_com_som(convite, config, ao_receber, Box::new(|_| {}))
    }

    /// Como [`Recepcao::conectar`], e `ao_receber_som` recebe cada pacote de som (também na
    /// thread da rede).
    pub fn conectar_com_som(
        convite: &str,
        config: ConfigConexao,
        ao_receber: Box<dyn FnMut(QuadroRecebido) + Send>,
        ao_receber_som: Box<dyn FnMut(SomRecebido) + Send>,
    ) -> Result<Self, ErroRede> {
        let convite = Convite::ler(convite)?;
        let estado: Compartilhado = Arc::new(Mutex::new(EstadoSessao::default()));
        let info = Arc::new(Mutex::new(Info {
            fase: Some(FaseRecepcao::Procurando),
            ..Info::default()
        }));
        let controle = Arc::new(Mutex::new(Controle::default()));
        let (estado_t, info_t, controle_t) = (
            Arc::clone(&estado),
            Arc::clone(&info),
            Arc::clone(&controle),
        );
        let thread = thread::Builder::new()
            .name("recepcao".into())
            .spawn(move || {
                if let Err(e) = rodar(
                    &convite,
                    &config,
                    ao_receber,
                    ao_receber_som,
                    &estado_t,
                    &info_t,
                    &controle_t,
                ) {
                    travar(&estado_t).fim = Some(e);
                }
            })?;
        Ok(Self {
            estado,
            info,
            controle,
            thread: Some(thread),
        })
    }

    pub fn estado(&self) -> EstadoRecepcao {
        let estado = travar(&self.estado).clone();
        let info = travar(&self.info);
        let fase = match (&estado.fim, estado.conectada) {
            (Some(motivo), _) => FaseRecepcao::Encerrada(motivo.clone()),
            (None, true) => FaseRecepcao::Conectada,
            (None, false) => info.fase.clone().unwrap_or(FaseRecepcao::Procurando),
        };
        EstadoRecepcao {
            fase,
            anfitriao: info.anfitriao.clone(),
            encontro: info.encontro.clone(),
            codigo_seguranca: estado.codigo_seguranca,
            codec: estado.codec,
            imagem: info.imagem,
            sem_sinal: estado.conectada
                && estado
                    .ultimo_sinal
                    .is_some_and(|t| t.elapsed() > avisos::SEM_SINAL),
            resolucao: info.resolucao,
            limitada: info.limitada,
            maximo: info.maximo,
            permissao: info.permissao,
            pessoas: info.pessoas.clone(),
            voce: info.voce,
            quadros: estado.quadros,
            bytes: estado.bytes,
        }
    }

    /// Pede um quadro-chave a quem transmite (ex.: o decodificador perdeu o fio).
    pub fn pedir_quadro_chave(&self) {
        if let Some(fila) = &travar(&self.controle).fila {
            let _ = fila.try_send(Entrada::PedirChave);
        }
    }

    fn avisar(&self, aviso: Aviso) {
        if let Some(fila) = &travar(&self.controle).fila {
            let _ = fila.try_send(Entrada::Aviso(aviso));
        }
    }

    /// Escolhe a resolução só desta pessoa (`None` = automático).
    pub fn escolher_resolucao(&self, resolucao: Option<Resolucao>) {
        self.avisar(Aviso::Resolucao {
            linhas: resolucao.map(Resolucao::linhas),
        });
    }

    /// Aponta ou desenha na imagem, se quem transmite permitir. Quem desenha vê na hora; quem
    /// transmite confere a permissão e repassa aos outros.
    pub fn desenhar(&self, nome: &str, comando: Comando) {
        let Some(comando) = comando.conferir() else {
            return;
        };
        {
            let mut info = travar(&self.info);
            if info.permissao < comando.exige() {
                return;
            }
            let voce = info.voce;
            info.lousa.aplicar(voce, nome, &comando, false);
        }
        self.avisar(Aviso::Desenho {
            autor: 0,
            nome: String::new(),
            comando,
        });
    }

    /// O que está desenhado agora.
    pub fn lousa(&self) -> Lousa {
        let mut info = travar(&self.info);
        info.lousa.envelhecer();
        info.lousa.clone()
    }

    /// O que aconteceu na sala desde a última chamada.
    pub fn acontecimentos(&self) -> Vec<Acontecimento> {
        travar(&self.info).acontecimentos.drain(..).collect()
    }
}

impl Drop for Recepcao {
    fn drop(&mut self) {
        {
            let mut controle = travar(&self.controle);
            controle.cancelada = true;
            if let Some(fila) = &controle.fila {
                let _ = fila.try_send(Entrada::Parar(Causa::VoceSaiu));
            }
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Conversa pela sala: o que é preciso para selar mensagens e conferir quem transmite.
struct Sala {
    convite: Convite,
    identidade: cripto::Identidade,
    eu: String,
    canal: Canal,
}

impl Sala {
    fn selar(&self, mensagem: &Mensagem) -> Vec<u8> {
        cripto::selar(
            &self.convite.chave,
            &self.convite.sala,
            &self.identidade,
            &mensagem.json(),
        )
    }

    /// Próxima mensagem para este lado (ou para todos), com quem a assinou.
    fn receber(&mut self, prazo: Duration) -> Option<(Mensagem, [u8; 32])> {
        let envelope = self.canal.receber(prazo)?;
        let (corpo, identidade) =
            cripto::abrir(&self.convite.chave, &self.convite.sala, &envelope)?;
        let mensagem = Mensagem::ler(&corpo)?;
        if mensagem.para().is_some_and(|p| p != self.eu) {
            return None;
        }
        Some((mensagem, identidade))
    }
}

fn rodar(
    convite: &Convite,
    config: &ConfigConexao,
    ao_receber: Box<dyn FnMut(QuadroRecebido) + Send>,
    ao_receber_som: Box<dyn FnMut(SomRecebido) + Send>,
    estado: &Compartilhado,
    info: &Arc<Mutex<Info>>,
    controle: &Arc<Mutex<Controle>>,
) -> Result<(), ErroRede> {
    let mut sala = Sala {
        convite: convite.clone(),
        identidade: config.identidade.clone(),
        eu: hex(&cripto::aleatorio::<8>()),
        canal: Canal::abrir(&config.encontro, &convite.sala)?,
    };
    // Procura o roteador enquanto espera ser aceito.
    let roteador = config.abrir_porta.then(Roteador::procurar);
    let efemera = Efemera::nova();
    let pedido = sala.selar(&Mensagem::Pedido {
        de: sala.eu.clone(),
        nome: limpar_nome(&config.nome),
        efemera: b64(&efemera.publica),
    });

    // 1. Pedir para entrar até quem transmite aceitar ou recusar.
    let inicio = Instant::now();
    let mut ultimo_envio: Option<Instant> = None;
    // Quem transmite: número na sala e identidade (a primeira que responder).
    let mut anfitriao: Option<(String, [u8; 32])> = None;
    let aceito = loop {
        if travar(controle).cancelada {
            return Ok(());
        }
        let situacao = sala.canal.situacao();
        travar(info).encontro = situacao.clone();
        if ultimo_envio.is_none_or(|t| t.elapsed() > REPETIR) && situacao.conectados > 0 {
            sala.canal.enviar(&pedido);
            ultimo_envio = Some(Instant::now());
        }
        if anfitriao.is_none() && inicio.elapsed() > PRAZO_SEM_RESPOSTA {
            return Err(if situacao.conectados == 0 {
                ErroRede::nova(Causa::SemEncontro, situacao.erro.unwrap_or_default())
            } else {
                Causa::SemResposta.into()
            });
        }
        let Some((mensagem, identidade)) = sala.receber(Duration::from_millis(100)) else {
            continue;
        };
        // O convite diz de quem ele é: qualquer outra identidade na sala é ignorada.
        if !convite.e_de(&identidade) {
            continue;
        }
        // Depois da primeira resposta, só vale o que vier da mesma abertura do app.
        if anfitriao
            .as_ref()
            .is_some_and(|(de, id)| *de != mensagem.de() || *id != identidade)
        {
            continue;
        }
        let pessoa = |nome: &str| Pessoa {
            nome: limpar_nome(nome),
            identidade,
            resumo: resumo(&identidade),
        };
        match mensagem {
            Mensagem::NaFila { de, nome, .. } => {
                anfitriao = Some((de, identidade));
                let mut i = travar(info);
                i.anfitriao = Some(pessoa(&nome));
                i.fase = Some(FaseRecepcao::Esperando);
            }
            Mensagem::Recusado { motivo, .. } => {
                return Err(match motivo {
                    Recusa::Recusado => Causa::Recusado.into(),
                    Recusa::Cheia => Causa::Cheia.into(),
                    Recusa::Erro => ErroRede {
                        lado: crate::Lado::Outro,
                        ..ErroRede::interno("erro no PC de quem transmite")
                    },
                });
            }
            Mensagem::Encerrada { .. } if anfitriao.is_some() => {
                return Err(Causa::TransmissaoTerminou.into());
            }
            Mensagem::Aceito {
                de,
                nome,
                efemera: efemera_dele,
                efemera_do_pedido,
                oferta,
                diagnostico,
                ..
            } if de_b64_32(&efemera_do_pedido) == Some(efemera.publica) => {
                let Some(efemera_dele) = de_b64_32(&efemera_dele) else {
                    continue;
                };
                anfitriao = Some((de.clone(), identidade));
                {
                    let mut i = travar(info);
                    i.anfitriao = Some(pessoa(&nome));
                    i.fase = Some(FaseRecepcao::Conectando);
                    i.acontecer(Acontecimento::Aceito);
                }
                break (de, efemera_dele, oferta, diagnostico);
            }
            _ => {}
        }
    };
    let (de_anfitriao, efemera_dele, oferta, diagnostico) = aceito;
    let identidade_anfitriao = anfitriao.map(|(_, id)| id).unwrap_or_default();

    // 2. Abrir a oferta (só esta ponta consegue) e responder.
    let chave = efemera.chave_do_par(&efemera_dele, &convite.sala)?;
    let oferta = SdpOffer::from_sdp_string(&chave.decifrar(&oferta)?)
        .map_err(|e| ErroRede::interno(format!("oferta inválida: {e}")))?;
    let mut rtc = sessao::nova_rtc(&config.codecs());
    let (fila, recebe) = mpsc::sync_channel(TAMANHO_DA_FILA);
    let outro_diagnostico = diagnostico.and_then(|d| ler_diagnostico(&chave, &d));
    let (sockets, meu_diagnostico) =
        Sockets::abrir(&mut rtc, &fila, config.usar_stun, roteador.as_ref())?;
    let resposta = rtc
        .sdp_api()
        .accept_offer(oferta)
        .map_err(|e| ErroRede::interno(format!("não deu para aceitar a oferta: {e}")))?;
    let resposta = sala.selar(&Mensagem::Resposta {
        de: sala.eu.clone(),
        para: de_anfitriao.clone(),
        efemera_do_aceito: b64(&efemera_dele),
        resposta: chave.cifrar(&resposta.to_sdp_string()),
        diagnostico: cifrar_diagnostico(&chave, &meu_diagnostico),
    });
    sala.canal.enviar(&resposta);

    {
        let mut c = travar(controle);
        if c.cancelada {
            let saiu = sala.selar(&Mensagem::Saiu {
                de: sala.eu.clone(),
                para: de_anfitriao,
            });
            sala.canal.enviar(&saiu);
            return Ok(());
        }
        c.fila = Some(fila.clone());
    }

    // 3. Enquanto o vídeo corre, outra thread cuida da sala: repete a resposta até conectar,
    // avisa se quem transmite encerrar e diz "saí" ao terminar.
    let fim = Arc::new(AtomicBool::new(false));
    let vigia = {
        let fim = Arc::clone(&fim);
        let estado = Arc::clone(estado);
        let info = Arc::clone(info);
        thread::Builder::new().name("sala".into()).spawn(move || {
            vigiar_sala(
                sala,
                &de_anfitriao,
                identidade_anfitriao,
                &resposta,
                &fila,
                &estado,
                &info,
                &fim,
            );
        })?
    };
    let sessao = Sessao::nova(
        rtc,
        sockets,
        Papel::Assiste {
            ao_receber,
            ao_receber_som,
        },
        Pontas {
            minha_identidade: config.identidade.publica(),
            outra_identidade: identidade_anfitriao,
            meu_diagnostico,
            outro_diagnostico,
        },
        Arc::clone(estado),
        Box::new({
            let info = Arc::clone(info);
            move |aviso| travar(&info).tratar_aviso(aviso)
        }),
    );
    sessao.rodar(recebe);
    fim.store(true, Ordering::Relaxed);
    let _ = vigia.join();
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn vigiar_sala(
    mut sala: Sala,
    de_anfitriao: &str,
    identidade_anfitriao: [u8; 32],
    resposta: &[u8],
    fila: &SyncSender<Entrada>,
    estado: &Compartilhado,
    info: &Arc<Mutex<Info>>,
    fim: &AtomicBool,
) {
    let inicio = Instant::now();
    let mut ultimo_envio = Instant::now();
    while !fim.load(Ordering::Relaxed) {
        travar(info).encontro = sala.canal.situacao();
        let conectada = travar(estado).conectada;
        if !conectada
            && ultimo_envio.elapsed() > REPETIR
            && inicio.elapsed() < Duration::from_secs(30)
        {
            sala.canal.enviar(resposta);
            ultimo_envio = Instant::now();
        }
        if let Some((Mensagem::Encerrada { de }, identidade)) =
            sala.receber(Duration::from_millis(100))
            && de == de_anfitriao
            && identidade == identidade_anfitriao
        {
            let _ = fila.try_send(Entrada::Parar(Causa::TransmissaoTerminou));
        }
    }
    let saiu = sala.selar(&Mensagem::Saiu {
        de: sala.eu.clone(),
        para: de_anfitriao.to_string(),
    });
    sala.canal.enviar(&saiu);
    // Descartar a sala manda o aviso e fecha a conexão com o meio de encontro.
}
