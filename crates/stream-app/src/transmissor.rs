//! O motor de quem transmite: captura, prévia privada, encoders, som, sala e clipe de teste.
//!
//! Não desenha nada. [`Transmissor::cuidar`] roda na `logic` do app, que continua com a janela
//! minimizada ou escondida: a transmissão nunca depende de a tela estar aberta.
//!
//! A sala continua aberta quando a janela transmitida fecha ou quando se troca de fonte.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui;
use stream_audio::{CapturaDeSom, FonteDeSom, PacoteDeAudio};
use stream_capture::{Borda, Captura, ConsumidorGpu, ErroCaptura, FonteId, Opcoes, QuadroGpu};
use stream_core::{CodecDeVideo, Resolucao, Versao, VersaoEmUso, bitrate_para};
use stream_encode::{GravadorMp4, Grupo};
use stream_net::desenho::Comando;
use stream_net::{Acontecimento, Emissor, ErroRede, Quadro, SituacaoDaImagem, Som, Transmissao};

use crate::lista::{Item, Lista};
use crate::medidas::{MedidaDeTaxa, Medidor, travar};
use crate::perfil::Perfil;
use crate::textos::{T, t, tf};

/// Duração do clipe de teste.
const SEGUNDOS_DE_TESTE: f64 = 10.0;
/// Quadros por segundo do vídeo enviado.
const QUADROS_POR_SEGUNDO: u32 = 60;

/// Algo que o app conta com som e nos overlays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Novidade {
    Inicio,
    Fim,
    Sala(Acontecimento),
}

/// De onde vem o som, como escolhido na tela.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EscolhaDeSom {
    /// Janela: só o aplicativo dela (onde o sistema permite). Tela: o PC inteiro.
    Automatico,
    PcInteiro,
    Aplicativo {
        pid: u32,
        nome: String,
    },
    Nenhum,
}

/// Deixa os quadros chegarem aos encoders só quando a fonte está no ar.
struct ComChave {
    dentro: Box<dyn ConsumidorGpu>,
    no_ar: Arc<AtomicBool>,
}

impl ConsumidorGpu for ComChave {
    fn quadro(&mut self, quadro: &QuadroGpu<'_>) {
        if self.no_ar.load(Ordering::Acquire) {
            self.dentro.quadro(quadro);
        }
    }
}

/// Uma fonte sendo capturada: a que está no ar ou a da prévia privada.
pub struct Fluxo {
    pub item: Item,
    captura: Captura,
    grupo: Grupo,
    no_ar: Arc<AtomicBool>,
    pub imagem: Option<egui::TextureHandle>,
    /// Tamanho real da fonte em pixels.
    pub tamanho: (u32, u32),
    pub medidor: Medidor,
}

impl Fluxo {
    /// Traz a imagem nova, se houver.
    fn receber(&mut self, ctx: &egui::Context) {
        let Some(quadro) = self.captura.ultimo_quadro() else {
            return;
        };
        self.medidor.contar();
        self.tamanho = (quadro.largura_original, quadro.altura_original);
        let imagem = egui::ColorImage::from_rgba_unmultiplied(
            [quadro.largura as usize, quadro.altura as usize],
            &quadro.rgba,
        );
        match &mut self.imagem {
            Some(textura) => textura.set(imagem, egui::TextureOptions::LINEAR),
            None => {
                self.imagem =
                    Some(ctx.load_texture("previa", imagem, egui::TextureOptions::LINEAR));
            }
        }
    }

    pub fn borda(&self) -> Borda {
        self.captura.borda()
    }
}

/// O clipe de teste sendo gravado: o arquivo e a versão do vídeo que vai nele.
type Gravacao = Arc<Mutex<Option<(GravadorMp4, Versao)>>>;

pub struct Transmissor {
    perfil: Rc<RefCell<Perfil>>,
    ctx: egui::Context,
    pub lista: Lista,
    /// A fonte no ar (ou pronta para ir).
    pub atual: Option<Fluxo>,
    /// A fonte que só quem transmite está vendo, à espera de confirmação.
    pub previa: Option<Fluxo>,
    /// Escolha à espera de um "pode abrir": a prévia apareceria para quem assiste.
    pub avisar_da_previa: Option<Item>,
    /// Nome da fonte que fechou sozinha.
    pub perdida: Option<String>,
    pub erro: Option<String>,
    pub resolucao: Resolucao,
    pub sala: Option<Transmissao>,
    pub erro_da_sala: Option<ErroRede>,
    pub pausada: bool,
    interacao_antes: bool,
    emissor: Arc<Mutex<Option<Emissor>>>,
    taxas: Vec<(u64, MedidaDeTaxa)>,
    pub medida: MedidaDeTaxa,
    pub novidades: Vec<Novidade>,

    pub escolha_de_som: EscolhaDeSom,
    pub ganho: f32,
    pub som: Option<CapturaDeSom>,
    /// Fonte que a captura de som atual tentou abrir (mesmo que tenha dado erro).
    som_aberto: Option<FonteDeSom>,
    pub erro_do_som: Option<String>,

    gravacao: Gravacao,
    erro_da_gravacao: Arc<Mutex<Option<String>>>,
    pub gravando: Option<PathBuf>,
    /// Resultado do último clipe: o arquivo salvo ou o erro.
    pub clipe: Option<Result<PathBuf, String>>,
}

impl Transmissor {
    pub fn novo(ctx: &egui::Context, perfil: Rc<RefCell<Perfil>>) -> Self {
        let ganho = f32::from(perfil.borrow().configuracoes.ganho_do_som) / 100.0;
        Self {
            perfil,
            ctx: ctx.clone(),
            lista: Lista::nova(ctx),
            atual: None,
            previa: None,
            avisar_da_previa: None,
            perdida: None,
            erro: None,
            resolucao: Resolucao::P1080,
            sala: None,
            erro_da_sala: None,
            pausada: false,
            interacao_antes: false,
            emissor: Arc::default(),
            taxas: Vec::new(),
            medida: MedidaDeTaxa::default(),
            novidades: Vec::new(),
            escolha_de_som: EscolhaDeSom::Automatico,
            ganho: ganho.clamp(1.0, stream_audio::GANHO_MAXIMO),
            som: None,
            som_aberto: None,
            erro_do_som: None,
            gravacao: Arc::default(),
            erro_da_gravacao: Arc::default(),
            gravando: None,
            clipe: None,
        }
    }

    pub fn ao_vivo(&self) -> bool {
        self.sala.is_some()
    }

    /// Quem está assistindo, pelo nome.
    pub fn nomes(&self) -> Vec<String> {
        self.sala.as_ref().map_or_else(Vec::new, |s| {
            s.espectadores()
                .into_iter()
                .filter(|e| e.conectado)
                .map(|e| e.pessoa.nome)
                .collect()
        })
    }

    /// Abre a captura de uma fonte. Ela só chega aos encoders com `no_ar`.
    fn capturar(&self, item: &Item, no_ar: bool) -> Result<Fluxo, String> {
        let ctx = self.ctx.clone();
        let emissor = Arc::clone(&self.emissor);
        let gravacao = Arc::clone(&self.gravacao);
        let erro_da_gravacao = Arc::clone(&self.erro_da_gravacao);
        // Cada pacote do encoder vai para quem está assistindo e para o clipe, se houver um.
        let destino: stream_encode::DestinoCompartilhado = Arc::new(move |pacote| {
            if let Some(emissor) = travar(&emissor).as_ref()
                && emissor.tem_espectadores()
            {
                emissor.enviar(&Quadro {
                    versao: pacote.versao,
                    dados: pacote.dados.as_slice().into(),
                    tempo_100ns: pacote.tempo_100ns,
                    chave: pacote.chave,
                });
            }
            let mut gravacao = travar(&gravacao);
            if let Some((gravador, versao)) = gravacao.as_mut()
                && *versao == pacote.versao
                && let Err(e) = gravador.escrever(pacote)
            {
                *gravacao = None;
                *travar(&erro_da_gravacao) = Some(e.to_string());
            }
        });
        let grupo = Grupo::default();
        let no_ar = Arc::new(AtomicBool::new(no_ar));
        let consumidor = ComChave {
            dentro: stream_encode::codificadores(grupo.clone(), destino),
            no_ar: Arc::clone(&no_ar),
        };
        let opcoes = Opcoes {
            mostrar_borda: self.perfil.borrow().configuracoes.mostrar_borda,
            ..Opcoes::default()
        };
        let captura = Captura::iniciar(
            item.fonte.id,
            opcoes,
            Arc::new(move || ctx.request_repaint()),
            Some(Box::new(consumidor)),
        )
        .map_err(|e| {
            tf(
                T::NaoCapturou,
                &[("nome", &item.nome()), ("erro", &texto_da_captura(&e))],
            )
        })?;
        Ok(Fluxo {
            item: item.clone(),
            captura,
            grupo,
            no_ar,
            imagem: None,
            tamanho: (0, 0),
            medidor: Medidor::default(),
        })
    }

    /// A pessoa clicou numa fonte da lista.
    pub fn escolher(&mut self, item: &Item) {
        self.erro = None;
        let mesma = |f: &Option<Fluxo>| {
            f.as_ref()
                .is_some_and(|f| f.item.fonte.id == item.fonte.id)
                // A escolha do sistema é sempre uma pergunta nova.
                && !item.fonte.e_escolha_do_sistema()
        };
        if mesma(&self.atual) {
            self.cancelar_previa();
            return;
        }
        if mesma(&self.previa) {
            return;
        }
        if self.ao_vivo() && self.perfil.borrow().configuracoes.previa_privada {
            // No Linux o Stream não consegue se esconder da captura: com a tela inteira no ar, a
            // prévia apareceria para quem assiste.
            let apareceria = cfg!(target_os = "linux")
                && self.atual.as_ref().is_some_and(|a| a.item.e_tela())
                && !self.pausada;
            if apareceria {
                self.avisar_da_previa = Some(item.clone());
            } else {
                self.abrir_previa(item);
            }
        } else {
            self.trocar(item);
        }
    }

    pub fn abrir_previa(&mut self, item: &Item) {
        self.avisar_da_previa = None;
        self.previa = None;
        match self.capturar(item, false) {
            Ok(fluxo) => self.previa = Some(fluxo),
            Err(e) => self.erro = Some(e),
        }
    }

    pub fn cancelar_previa(&mut self) {
        self.previa = None;
        self.avisar_da_previa = None;
    }

    /// Põe no ar o que estava só na prévia, com a mesma captura (no Wayland, abrir outra faria o
    /// sistema perguntar de novo).
    pub fn confirmar_previa(&mut self) {
        let Some(fluxo) = self.previa.take() else {
            return;
        };
        // Primeiro sai a antiga: duas fontes nunca mandam quadros ao mesmo tempo.
        self.atual = None;
        fluxo.grupo.definir_versoes(&self.versoes());
        fluxo.no_ar.store(true, Ordering::Release);
        self.entrar_no_ar(fluxo);
    }

    /// Troca direta, sem prévia.
    fn trocar(&mut self, item: &Item) {
        self.atual = None;
        self.previa = None;
        match self.capturar(item, true) {
            Ok(fluxo) => {
                fluxo.grupo.definir_versoes(&self.versoes());
                self.entrar_no_ar(fluxo);
            }
            Err(e) => self.erro = Some(e),
        }
        self.avisar_situacao();
    }

    fn entrar_no_ar(&mut self, fluxo: Fluxo) {
        self.atual = Some(fluxo);
        self.perdida = None;
        self.medida = MedidaDeTaxa::default();
        // O que estava desenhado era sobre a outra imagem.
        if let Some(sala) = &self.sala {
            sala.desenhar("", Comando::Limpar { autor: None });
        }
        self.avisar_situacao();
    }

    /// Conta a quem assiste se a imagem está no ar, pausada ou parada.
    fn avisar_situacao(&self) {
        if let Some(sala) = &self.sala {
            sala.definir_imagem(if self.pausada {
                SituacaoDaImagem::Pausada
            } else if self.atual.is_some() {
                SituacaoDaImagem::Ativa
            } else {
                SituacaoDaImagem::Parada
            });
        }
    }

    /// Versões do vídeo que precisam de encoder agora.
    fn versoes(&self) -> Vec<VersaoEmUso> {
        let mut versoes = match &self.sala {
            // Pausada, nada sai: nem vale a pena codificar.
            Some(_) if self.pausada => Vec::new(),
            Some(sala) => sala.versoes(),
            None => Vec::new(),
        };
        // Sem ninguém assistindo, um H.264 mostra a placa funcionando; e o clipe é sempre H.264.
        let h264 = self.versao_h264();
        let gravando = self.gravando.is_some() && !versoes.iter().any(|v| v.versao == h264);
        if (versoes.is_empty() && !self.pausada) || gravando {
            let (l, a) = self.resolucao.caixa();
            versoes.push(VersaoEmUso {
                versao: h264,
                bitrate: bitrate_para(l, a, QUADROS_POR_SEGUNDO),
                quadros_por_segundo: QUADROS_POR_SEGUNDO,
            });
        }
        versoes
    }

    fn versao_h264(&self) -> Versao {
        Versao {
            codec: CodecDeVideo::H264,
            resolucao: self.resolucao,
        }
    }

    pub fn definir_resolucao(&mut self, resolucao: Resolucao) {
        // O clipe não muda de tamanho no meio.
        self.terminar_clipe();
        self.resolucao = resolucao;
        self.medida = MedidaDeTaxa::default();
        if let Some(sala) = &self.sala {
            sala.definir_video(resolucao, QUADROS_POR_SEGUNDO);
        }
    }

    pub fn abrir_sala(&mut self) {
        let mut config = self.perfil.borrow().conexao();
        config.codecs = stream_encode::codecs_suportados();
        match Transmissao::iniciar(config) {
            Ok(sala) => {
                sala.definir_video(self.resolucao, QUADROS_POR_SEGUNDO);
                *travar(&self.emissor) = Some(sala.emissor());
                self.sala = Some(sala);
                self.erro_da_sala = None;
                self.pausada = false;
                self.avisar_situacao();
                self.novidades.push(Novidade::Inicio);
            }
            Err(e) => self.erro_da_sala = Some(e),
        }
    }

    /// Encerra a transmissão. A prévia continua, só para quem transmitia.
    pub fn encerrar(&mut self) {
        *travar(&self.emissor) = None;
        if self.sala.take().is_some() {
            self.novidades.push(Novidade::Fim);
        }
        self.pausada = false;
        self.taxas.clear();
        self.cancelar_previa();
        self.perdida = None;
    }

    /// Pausar: quem assiste vê preto e não ouve nada. A captura continua, só para a prévia.
    pub fn definir_pausa(&mut self, pausada: bool) {
        if self.ao_vivo() && self.pausada != pausada {
            self.pausada = pausada;
            // Na pausa ninguém desenha; ao voltar, fica como a pessoa tinha deixado.
            if let Some(sala) = &self.sala {
                if pausada {
                    self.interacao_antes = sala.interacao();
                    sala.definir_interacao(false);
                } else {
                    sala.definir_interacao(self.interacao_antes);
                }
            }
            self.avisar_situacao();
        }
    }

    /// O trabalho de sempre. `visivel`: vale a pena atualizar a imagem da prévia.
    pub fn cuidar(&mut self, visivel: bool) {
        if self.ao_vivo() || self.atual.is_some() {
            self.ctx.request_repaint_after(Duration::from_millis(250));
        }
        self.cuidar_da_captura(visivel);
        self.atualizar_som();
        if let Some(fluxo) = &self.atual {
            fluxo.grupo.definir_versoes(&self.versoes());
            if self
                .sala
                .as_ref()
                .is_some_and(Transmissao::quadro_chave_pedido)
            {
                fluxo.grupo.pedir_quadro_chave();
            }
            let (quadros, bytes) = fluxo
                .grupo
                .paineis()
                .iter()
                .map(|(_, p)| p.estado())
                .fold((0, 0), |(q, b), e| (q + e.quadros, b + e.bytes));
            self.medida.atualizar(quadros, bytes);
        }
        if let Some(sala) = &self.sala {
            self.novidades
                .extend(sala.acontecimentos().into_iter().map(Novidade::Sala));
        }
        self.conferir_clipe();
    }

    fn cuidar_da_captura(&mut self, visivel: bool) {
        if let Some(erro) = self.previa.as_ref().and_then(|f| f.captura.erro()) {
            // Só a prévia cai; o que está no ar continua.
            let nome = self.previa.take().map(|f| f.item.nome());
            self.erro = Some(motivo_do_fim(&nome.unwrap_or_default(), &erro));
        }
        if let Some(erro) = self.atual.as_ref().and_then(|f| f.captura.erro()) {
            self.terminar_clipe();
            let nome = self.atual.take().map(|f| f.item.nome());
            let nome = nome.unwrap_or_default();
            // O som é cortado junto (em `atualizar_som`), para não vazar outra coisa.
            if erro == ErroCaptura::FonteIndisponivel {
                self.perdida = Some(nome);
            } else {
                self.erro = Some(motivo_do_fim(&nome, &erro));
                self.perdida = self.ao_vivo().then_some(nome);
            }
            self.avisar_situacao();
        }
        if visivel {
            for fluxo in [&mut self.atual, &mut self.previa].into_iter().flatten() {
                fluxo.receber(&self.ctx);
            }
        }
    }

    /// Quadros e bits por segundo de uma pessoa.
    pub fn taxa(&mut self, id: u64, quadros: u64, bytes: u64) -> &MedidaDeTaxa {
        let i = match self.taxas.iter().position(|(n, _)| *n == id) {
            Some(i) => i,
            None => {
                self.taxas.push((id, MedidaDeTaxa::default()));
                self.taxas.len() - 1
            }
        };
        let taxa = &mut self.taxas[i].1;
        taxa.atualizar(quadros, bytes);
        taxa
    }

    /// O que o encoder está fazendo, para o botão de detalhes.
    pub fn detalhes(&self) -> Vec<String> {
        let Some(fluxo) = &self.atual else {
            return Vec::new();
        };
        fluxo
            .grupo
            .paineis()
            .iter()
            .map(|(versao, painel)| {
                let e = painel.estado();
                if let Some(erro) = e.erro {
                    return format!("{}: {erro}", versao.codec.nome());
                }
                let mut partes = vec![versao.codec.nome().to_string()];
                partes.extend(e.encoder);
                if e.largura > 0 {
                    partes.push(format!("{} × {}", e.largura, e.altura));
                }
                partes.push(crate::medidas::megabits(f64::from(e.bitrate_alvo)));
                partes.join(" · ")
            })
            .collect()
    }

    /// Aplicativo da janela no ar, se for uma janela.
    pub fn app_da_janela(item: &Item) -> Option<(u32, String)> {
        match item.fonte.id {
            FonteId::Janela(janela) => stream_audio::processo_da_janela(janela),
            FonteId::Monitor(_) => None,
        }
    }

    /// De onde o som viria com esta fonte (`None`: sem som).
    fn fonte_de_som(&self, item: &Item) -> Option<FonteDeSom> {
        match &self.escolha_de_som {
            EscolhaDeSom::Nenhum => None,
            EscolhaDeSom::PcInteiro => Some(FonteDeSom::PcInteiro),
            EscolhaDeSom::Aplicativo { pid, .. } => Some(FonteDeSom::Aplicativo { pid: *pid }),
            EscolhaDeSom::Automatico => Some(match Self::app_da_janela(item) {
                Some((pid, _)) if stream_audio::suporta_som_de_aplicativo() => {
                    FonteDeSom::Aplicativo { pid }
                }
                _ => FonteDeSom::PcInteiro,
            }),
        }
    }

    /// Nome do som que iria com esta fonte, para a tela.
    pub fn nome_do_som(&self, item: &Item) -> String {
        match (&self.escolha_de_som, self.fonte_de_som(item)) {
            (_, None) => t(T::SemSom).into(),
            (EscolhaDeSom::Aplicativo { nome, .. }, _) => nome.clone(),
            (_, Some(FonteDeSom::PcInteiro)) => t(T::PcInteiro).into(),
            (_, Some(FonteDeSom::Aplicativo { .. })) => item.fonte.aplicativo.clone(),
        }
    }

    /// Abre, troca ou fecha a captura de som conforme a escolha e a fonte **no ar**. A prévia
    /// privada não muda o som.
    fn atualizar_som(&mut self) {
        let desejada = self
            .atual
            .as_ref()
            .filter(|_| stream_audio::suportado())
            .and_then(|f| self.fonte_de_som(&f.item));
        if desejada == self.som_aberto {
            return;
        }
        self.som = None;
        self.erro_do_som = None;
        self.som_aberto = desejada;
        let Some(fonte) = desejada else {
            return;
        };
        let emissor = Arc::clone(&self.emissor);
        let destino = Box::new(move |pacote: PacoteDeAudio| {
            if let Some(emissor) = travar(&emissor).as_ref()
                && emissor.tem_espectadores()
            {
                emissor.enviar_som(&Som {
                    dados: pacote.dados.into(),
                    tempo_100ns: pacote.tempo_100ns,
                });
            }
        });
        match CapturaDeSom::iniciar(fonte, destino) {
            Ok(captura) => {
                captura.definir_ganho(self.ganho);
                self.som = Some(captura);
            }
            Err(e) => self.erro_do_som = Some(e.to_string()),
        }
    }

    pub fn definir_ganho(&mut self, ganho: f32) {
        self.ganho = ganho;
        if let Some(som) = &self.som {
            som.definir_ganho(ganho);
        }
    }

    /// A captura de som levaria os avisos do próprio Stream junto.
    pub fn som_inclui_o_stream(&self) -> bool {
        self.ao_vivo()
            && self
                .som
                .as_ref()
                .is_some_and(|s| s.estado().inclui_o_stream)
    }

    /// Grava 10 s do que o encoder produz, num .mp4 na pasta de vídeos.
    pub fn gravar_clipe(&mut self) {
        let versao = self.versao_h264();
        let Some(fluxo) = &self.atual else {
            return;
        };
        let painel = fluxo
            .grupo
            .paineis()
            .into_iter()
            .find(|(v, _)| *v == versao)
            .map(|(_, p)| p.estado());
        // Com alguém assistindo noutro formato o H.264 ainda não abriu: usa o tamanho previsto.
        let (largura, altura) = match painel {
            Some(e) if e.largura > 0 => (e.largura, e.altura),
            _ => stream_encode::tamanho_de_envio(
                fluxo.tamanho.0.max(2),
                fluxo.tamanho.1.max(2),
                self.resolucao.caixa(),
            ),
        };
        let gravador = proximo_arquivo_de_teste()
            .map_err(|e| e.to_string())
            .and_then(|caminho| {
                GravadorMp4::novo(&caminho, largura, altura, QUADROS_POR_SEGUNDO)
                    .map(|g| (g, caminho))
                    .map_err(|e| e.to_string())
            });
        match gravador {
            Ok((gravador, caminho)) => {
                *travar(&self.erro_da_gravacao) = None;
                *travar(&self.gravacao) = Some((gravador, versao));
                self.gravando = Some(caminho);
                self.clipe = None;
                fluxo.grupo.pedir_quadro_chave();
            }
            Err(e) => self.clipe = Some(Err(e)),
        }
    }

    fn conferir_clipe(&mut self) {
        if self.gravando.is_none() {
            return;
        }
        if let Some(e) = travar(&self.erro_da_gravacao).take() {
            self.gravando = None;
            self.clipe = Some(Err(e));
            return;
        }
        let segundos = travar(&self.gravacao)
            .as_ref()
            .map_or(0.0, |(g, _)| g.segundos());
        if segundos >= SEGUNDOS_DE_TESTE {
            self.terminar_clipe();
        }
    }

    fn terminar_clipe(&mut self) {
        let Some(caminho) = self.gravando.take() else {
            return;
        };
        let gravador = travar(&self.gravacao).take();
        self.clipe = Some(match gravador.map(|(g, _)| g.finalizar()) {
            Some(Ok(())) => Ok(caminho),
            Some(Err(e)) => Err(e.to_string()),
            None => Err(String::new()),
        });
    }
}

impl Drop for Transmissor {
    fn drop(&mut self) {
        self.terminar_clipe();
    }
}

fn motivo_do_fim(nome: &str, erro: &ErroCaptura) -> String {
    match erro {
        ErroCaptura::FonteIndisponivel => tf(T::FonteFechou, &[("nome", &nome)]),
        outro => tf(
            T::CapturaParou,
            &[("nome", &nome), ("erro", &texto_da_captura(outro))],
        ),
    }
}

/// O erro da captura no idioma da interface, com o detalhe técnico quando há um.
pub fn texto_da_captura(e: &ErroCaptura) -> String {
    match e {
        ErroCaptura::NaoSuportado => t(T::SemCaptura).into(),
        ErroCaptura::FonteIndisponivel => t(T::FonteIndisponivel).into(),
        ErroCaptura::Sistema(detalhe) => detalhe.clone(),
    }
}

/// Próximo nome livre em Vídeos/Stream: "teste-1.mp4", "teste-2.mp4"...
fn proximo_arquivo_de_teste() -> std::io::Result<PathBuf> {
    let base = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let pasta = base.join("Videos").join("Stream");
    std::fs::create_dir_all(&pasta)?;
    let mut n = 1;
    loop {
        let caminho = pasta.join(format!("teste-{n}.mp4"));
        if !caminho.exists() {
            return Ok(caminho);
        }
        n += 1;
    }
}

/// Abre a pasta do arquivo (no Windows e no Mac, com o arquivo selecionado).
pub fn abrir_pasta_com(caminho: &std::path::Path) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer")
        .arg(format!("/select,{}", caminho.display()))
        .spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open")
        .arg("-R")
        .arg(caminho)
        .spawn();
    #[cfg(not(any(windows, target_os = "macos")))]
    if let Some(pasta) = caminho.parent() {
        let _ = std::process::Command::new("xdg-open").arg(pasta).spawn();
    }
}
