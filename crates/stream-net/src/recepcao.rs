//! Lado de quem assiste: conecta no código da transmissão e recebe o vídeo.

use std::net::{SocketAddr, TcpStream};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use str0m::change::SdpAnswer;
use str0m::media::{Direction, MediaKind};

use crate::sessao::{
    self, Compartilhado, Entrada, EstadoSessao, Papel, Sessao, Sockets, TAMANHO_DA_FILA, travar,
};
use crate::transmissao::vigiar_tcp;
use crate::{ErroRede, ler_codigo, sinalizacao};

/// Um quadro H.264 recebido (Annex B), na ordem em que chegou.
pub struct QuadroRecebido {
    pub dados: Arc<[u8]>,
    /// `false` se faltou pacote antes dele: a imagem pode sair quebrada até o próximo
    /// quadro-chave (que já foi pedido).
    pub contiguo: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FaseRecepcao {
    /// Procurando a transmissão e abrindo a conexão direta.
    Conectando,
    /// Conexão direta e cifrada aberta.
    Conectada,
    /// Acabou (o texto diz por quê).
    Encerrada(String),
}

#[derive(Debug, Clone)]
pub struct EstadoRecepcao {
    pub fase: FaseRecepcao,
    pub endereco: SocketAddr,
    pub codigo_seguranca: Option<String>,
    pub quadros: u64,
    pub bytes: u64,
}

/// Conexão com uma transmissão. Fecha ao ser descartada.
pub struct Recepcao {
    endereco: SocketAddr,
    estado: Compartilhado,
    controle: Arc<Mutex<Controle>>,
    thread: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct Controle {
    fila: Option<SyncSender<Entrada>>,
    tcp: Option<TcpStream>,
    /// Pediram para sair antes da sessão começar.
    cancelada: bool,
}

impl Recepcao {
    /// Começa a conectar em segundo plano. Só falha na hora se o código for inválido; o resto
    /// aparece em [`Recepcao::estado`]. `ao_receber` roda na thread da rede para cada quadro.
    pub fn conectar(
        codigo: &str,
        ao_receber: Box<dyn FnMut(QuadroRecebido) + Send>,
    ) -> Result<Self, ErroRede> {
        let endereco = ler_codigo(codigo)?;
        let estado: Compartilhado = Arc::new(Mutex::new(EstadoSessao::default()));
        let controle = Arc::new(Mutex::new(Controle::default()));
        let (estado_t, controle_t) = (Arc::clone(&estado), Arc::clone(&controle));
        let thread = thread::Builder::new()
            .name("recepcao".into())
            .spawn(move || {
                if let Err(e) = rodar(endereco, ao_receber, &estado_t, &controle_t) {
                    travar(&estado_t).fim = Some(e.0);
                }
            })?;
        Ok(Self {
            endereco,
            estado,
            controle,
            thread: Some(thread),
        })
    }

    pub fn estado(&self) -> EstadoRecepcao {
        let estado = travar(&self.estado).clone();
        let fase = match (&estado.fim, estado.conectada) {
            (Some(motivo), _) => FaseRecepcao::Encerrada(motivo.clone()),
            (None, true) => FaseRecepcao::Conectada,
            (None, false) => FaseRecepcao::Conectando,
        };
        EstadoRecepcao {
            fase,
            endereco: self.endereco,
            codigo_seguranca: estado.codigo_seguranca,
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
}

impl Drop for Recepcao {
    fn drop(&mut self) {
        {
            let mut controle = travar(&self.controle);
            controle.cancelada = true;
            if let Some(fila) = &controle.fila {
                let _ = fila.try_send(Entrada::Parar("você saiu".into()));
            }
            if let Some(tcp) = &controle.tcp {
                let _ = tcp.shutdown(std::net::Shutdown::Both);
            }
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn rodar(
    endereco: SocketAddr,
    ao_receber: Box<dyn FnMut(QuadroRecebido) + Send>,
    estado: &Compartilhado,
    controle: &Arc<Mutex<Controle>>,
) -> Result<(), ErroRede> {
    let mut tcp = TcpStream::connect_timeout(&endereco, Duration::from_secs(5)).map_err(|_| {
        ErroRede(format!(
            "ninguém respondeu em {endereco} (confira o código e se a transmissão está aberta)"
        ))
    })?;
    let _ = tcp.set_nodelay(true);
    tcp.set_read_timeout(Some(Duration::from_secs(10)))?;
    {
        let mut c = travar(controle);
        if c.cancelada {
            return Ok(());
        }
        c.tcp = Some(tcp.try_clone()?);
    }

    let mut rtc = sessao::nova_rtc();
    let (fila, recebe) = mpsc::sync_channel(TAMANHO_DA_FILA);
    let sockets = Sockets::abrir(&mut rtc, &fila)?;
    let mut mudanca = rtc.sdp_api();
    mudanca.add_media(MediaKind::Video, Direction::RecvOnly, None, None, None);
    let (oferta, pendente) = mudanca
        .apply()
        .ok_or_else(|| ErroRede("não deu para montar a oferta".into()))?;
    sinalizacao::enviar(&mut tcp, sinalizacao::VERSAO, &oferta.to_sdp_string())?;

    let (cabecalho, corpo) = sinalizacao::receber(&mut tcp)
        .map_err(|e| ErroRede(format!("a transmissão não respondeu: {e}")))?;
    match cabecalho.as_str() {
        "OK" => {}
        "ERRO" => return Err(ErroRede(format!("a transmissão recusou: {corpo}"))),
        _ => return Err(ErroRede("resposta inesperada da transmissão".into())),
    }
    let resposta = SdpAnswer::from_sdp_string(&corpo)
        .map_err(|e| ErroRede(format!("resposta inválida: {e}")))?;
    rtc.sdp_api()
        .accept_answer(pendente, resposta)
        .map_err(|e| ErroRede(format!("não deu para aceitar a resposta: {e}")))?;

    {
        let mut c = travar(controle);
        if c.cancelada {
            return Ok(());
        }
        c.fila = Some(fila.clone());
    }
    vigiar_tcp(tcp, fila, "quem transmitia encerrou a transmissão");
    let sessao = Sessao::nova(
        rtc,
        sockets,
        Papel::Assiste { ao_receber },
        Arc::clone(estado),
    );
    sessao.rodar(recebe);
    Ok(())
}
