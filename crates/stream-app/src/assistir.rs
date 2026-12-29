//! Tela Assistir: colar o convite, esperar a aprovação e ver a transmissão.
//!
//! O vídeo vem direto do PC de quem transmite, com o som sincronizado, e pode ir para tela cheia
//! ou picture-in-picture (janela pequena sempre por cima).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use eframe::egui::{self, Align, Layout, Margin, Rect, Sense, Stroke, Ui, UiBuilder, pos2, vec2};
use stream_audio::Reprodutor;
use stream_core::Resolucao;
use stream_decode::Decodificador;
use stream_net::{
    Causa, ErroRede, EstadoRecepcao, FaseRecepcao, Permissao, Recepcao, SituacaoDaImagem,
};
use stream_tema::botoes::{Acao, Lugar};

use crate::botoes::{self, Padrao};
use crate::desenho::{self, Prancheta};
use crate::erros::{self, Leitor};
use crate::medidas::{MedidaDeTaxa, Medidor, megabits};
use crate::perfil::{Perfil, Reconhecimento, texto_do_reconhecimento};
use crate::pip::{self, JanelaAnterior};
use crate::textos::{T, t, tf};
use crate::transmissor::Novidade;
use crate::transmitir::{encaixar, etiqueta, no_meio, pintar_imagem};
use crate::visual::componentes::{self as c, Botao, Cara};
use crate::visual::icones::Icone;
use crate::visual::{atual, caixa, cor};

/// Segundos que os controles ficam na tela cheia depois do último movimento do mouse.
const CONTROLES_VISIVEIS: f32 = 2.5;

pub struct Assistir {
    perfil: Rc<RefCell<Perfil>>,
    convite: String,
    conexao: Option<Conexao>,
    /// Erro ao conectar ou motivo do fim da última conexão.
    fim: Option<ErroRede>,
    tela_cheia: bool,
    /// Volume do som (0 a 5 = 500 %), guardado entre conexões e no perfil.
    volume: f32,
    mudo: bool,
    /// Resolução pedida; `None` deixa o app escolher pela rede.
    resolucao: Option<Resolucao>,
    com_pessoas: bool,
    desenhando: bool,
    prancheta: Prancheta,
    pub novidades: Vec<Novidade>,
    /// Como a janela estava antes do picture-in-picture; `Some` enquanto ele está ligado.
    pip: Option<JanelaAnterior>,
    /// Última posição e tamanho da janela normal (sem tela cheia, maximizada ou PiP).
    janela_normal: Option<(egui::Pos2, egui::Vec2)>,
    /// Quadros a esperar antes de voltar a anotar a janela normal: depois de sair do PiP, a
    /// janela leva uns quadros para voltar ao tamanho de antes.
    esperar_janela: u8,
}

/// Uma conexão aberta e o decodificador do vídeo dela.
struct Conexao {
    // A recepção vem antes do decodificador: ao fechar, para primeiro de receber quadros.
    recepcao: Recepcao,
    decodificador: Arc<Decodificador>,
    reprodutor: Arc<Reprodutor>,
    /// Horário do último quadro que chegou, para o clique dizer o que a pessoa via.
    quadro: Arc<AtomicI64>,
    imagem: Option<egui::TextureHandle>,
    medidor: Medidor,
    taxa: MedidaDeTaxa,
    /// Quem transmite já foi guardado nas pessoas conhecidas.
    lembrado: bool,
}

impl Assistir {
    pub fn nova(perfil: Rc<RefCell<Perfil>>) -> Self {
        let volume = f32::from(perfil.borrow().configuracoes.volume_ao_assistir) / 100.0;
        Self {
            perfil,
            convite: String::new(),
            conexao: None,
            fim: None,
            tela_cheia: false,
            volume: volume.clamp(0.0, stream_audio::GANHO_MAXIMO),
            mudo: false,
            resolucao: None,
            com_pessoas: true,
            desenhando: false,
            prancheta: Prancheta::nova(4),
            novidades: Vec::new(),
            pip: None,
            janela_normal: None,
            esperar_janela: 0,
        }
    }

    /// Só o vídeo na janela: a barra do app não aparece.
    pub fn so_video(&self) -> bool {
        self.tela_cheia || self.pip.is_some()
    }

    /// Quem transmite e quem está assistindo, para os overlays (`None` sem conexão).
    pub fn sala(&self) -> Option<(String, Vec<String>)> {
        let e = self.conexao.as_ref()?.recepcao.estado();
        (e.fase == FaseRecepcao::Conectada).then(|| {
            (
                e.anfitriao.map(|p| p.nome).unwrap_or_default(),
                e.pessoas.into_iter().map(|p| p.nome).collect(),
            )
        })
    }

    fn conectar(&mut self, ctx: &egui::Context) {
        self.sair(ctx);
        let ctx_decodificador = ctx.clone();
        let decodificador = Arc::new(Decodificador::novo(Arc::new(move || {
            ctx_decodificador.request_repaint();
        })));
        let reprodutor = Arc::new(Reprodutor::novo());
        reprodutor.definir_volume(self.volume_efetivo());
        let quadro = Arc::new(AtomicI64::new(0));
        let (d, r_video, r_som, ultimo) = (
            Arc::clone(&decodificador),
            Arc::clone(&reprodutor),
            Arc::clone(&reprodutor),
            Arc::clone(&quadro),
        );
        let mut conexao = self.perfil.borrow().conexao();
        conexao.codecs = stream_decode::codecs_suportados();
        let ao_receber = Box::new(move |q: stream_net::QuadroRecebido| {
            // O som usa a chegada de cada quadro para sair junto com a imagem.
            r_video.video_chegou(q.tempo_100ns, q.chegada);
            ultimo.store(q.tempo_100ns, Ordering::Relaxed);
            d.enviar(q.codec, q.dados);
        });
        let ao_receber_som = Box::new(move |s: stream_net::SomRecebido| {
            r_som.som_chegou(&s.dados, s.tempo_100ns, s.chegada);
        });
        match Recepcao::conectar_com_som(&self.convite, conexao, ao_receber, ao_receber_som) {
            Ok(recepcao) => {
                recepcao.escolher_resolucao(self.resolucao);
                self.fim = None;
                self.conexao = Some(Conexao {
                    recepcao,
                    decodificador,
                    reprodutor,
                    quadro,
                    imagem: None,
                    medidor: Medidor::default(),
                    taxa: MedidaDeTaxa::default(),
                    lembrado: false,
                });
            }
            Err(e) => self.fim = Some(e),
        }
    }

    fn volume_efetivo(&self) -> f32 {
        if self.mudo { 0.0 } else { self.volume }
    }

    /// Fecha a conexão e devolve a janela ao normal (sem PiP nem tela cheia).
    pub fn sair(&mut self, ctx: &egui::Context) {
        self.conexao = None;
        self.desenhando = false;
        if let Some(anterior) = &mut self.pip {
            anterior.tela_cheia = false;
        }
        self.sair_do_pip(ctx);
        self.definir_tela_cheia(ctx, false);
    }

    fn definir_tela_cheia(&mut self, ctx: &egui::Context, ligada: bool) {
        if self.tela_cheia != ligada {
            self.tela_cheia = ligada;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(ligada));
        }
    }

    /// Guarda onde está a janela normal, para o PiP voltar para lá (também quando ele começa
    /// em tela cheia ou com a janela maximizada).
    fn anotar_janela_normal(&mut self, ctx: &egui::Context) {
        if self.esperar_janela > 0 {
            self.esperar_janela -= 1;
            return;
        }
        if self.pip.is_some() || self.tela_cheia {
            return;
        }
        let janela = ctx.input(|i| {
            let v = i.viewport();
            let especial = v.maximized == Some(true)
                || v.fullscreen == Some(true)
                || v.minimized == Some(true);
            match (especial, v.outer_rect, v.inner_rect) {
                (false, Some(fora), Some(dentro)) => Some((fora.min, dentro.size())),
                _ => None,
            }
        });
        if janela.is_some() {
            self.janela_normal = janela;
        }
    }

    /// Janela pequena, sem bordas e sempre por cima, no canto inferior direito do monitor.
    /// O vídeo e o som seguem sem parar: só a janela muda.
    fn entrar_no_pip(&mut self, ctx: &egui::Context) {
        if self.pip.is_some() {
            return;
        }
        let (fora, maximizada, monitor) = ctx.input(|i| {
            let v = i.viewport();
            (v.outer_rect, v.maximized == Some(true), v.monitor_size)
        });
        self.pip = Some(JanelaAnterior {
            normal: self.janela_normal,
            maximizada,
            tela_cheia: self.tela_cheia,
        });
        self.definir_tela_cheia(ctx, false);
        if maximizada {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
        }
        let video = self
            .conexao
            .as_ref()
            .and_then(|c| c.imagem.as_ref())
            .map(|t| t.resolution_vec2());
        let tamanho = pip::tamanho_inicial(video);
        // Nos outros sistemas a janela já não tem as bordas do sistema.
        if cfg!(target_os = "macos") {
            ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(false));
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
            egui::WindowLevel::AlwaysOnTop,
        ));
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(pip::TAMANHO_MINIMO));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(tamanho));
        if let Some(area) = area_util_do_monitor(ctx, fora, monitor) {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pip::posicao_no_canto(
                area, tamanho,
            )));
        }
    }

    /// Devolve a janela exatamente como estava antes do PiP.
    fn sair_do_pip(&mut self, ctx: &egui::Context) {
        let Some(anterior) = self.pip.take() else {
            return;
        };
        if cfg!(target_os = "macos") {
            ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(true));
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
            egui::WindowLevel::Normal,
        ));
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(
            crate::TAMANHO_MINIMO_DA_JANELA,
        ));
        match anterior.normal {
            Some((posicao, tamanho)) => {
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(tamanho));
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(posicao));
            }
            // Nunca se viu a janela normal (estava maximizada desde o começo): usa o tamanho
            // de abertura do app, que é para onde ela volta ao sair do maximizado.
            None => ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(
                crate::TAMANHO_INICIAL_DA_JANELA,
            )),
        }
        if anterior.maximizada {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
        }
        self.definir_tela_cheia(ctx, anterior.tela_cheia);
        self.esperar_janela = 10;
    }

    /// O trabalho de sempre, também com a janela minimizada.
    pub fn cuidar(&mut self, ctx: &egui::Context) {
        let Some(conexao) = &mut self.conexao else {
            return;
        };
        ctx.request_repaint_after(Duration::from_millis(250));
        if conexao.decodificador.precisa_quadro_chave() {
            conexao.recepcao.pedir_quadro_chave();
        }
        self.novidades.extend(
            conexao
                .recepcao
                .acontecimentos()
                .into_iter()
                .map(Novidade::Sala),
        );
        let estado = conexao.recepcao.estado();
        conexao.taxa.atualizar(estado.quadros, estado.bytes);
        // Conectou: lembra quem transmite para reconhecer da próxima vez.
        if estado.fase == FaseRecepcao::Conectada
            && !conexao.lembrado
            && let Some(anfitriao) = &estado.anfitriao
        {
            conexao.lembrado = true;
            self.perfil.borrow_mut().lembrar(anfitriao);
        }
        if let FaseRecepcao::Encerrada(motivo) = estado.fase {
            if motivo.causa == Causa::TransmissaoTerminou || conexao.lembrado {
                self.novidades.push(Novidade::Fim);
            }
            self.fim = Some(motivo);
            self.sair(ctx);
        }
    }

    /// Traz a imagem nova, se houver.
    fn receber(&mut self, ctx: &egui::Context) {
        let Some(conexao) = &mut self.conexao else {
            return;
        };
        let Some(quadro) = conexao.decodificador.ultimo_quadro() else {
            return;
        };
        conexao.medidor.contar();
        // Alfa sempre 255: "pré-multiplicado" dá o mesmo e é só uma cópia, sem conta por
        // pixel (em 4K são 8,3 milhões por quadro).
        let imagem = egui::ColorImage::from_rgba_premultiplied(
            [quadro.largura as usize, quadro.altura as usize],
            &quadro.rgba,
        );
        match &mut conexao.imagem {
            Some(textura) => textura.set(imagem, egui::TextureOptions::LINEAR),
            None => {
                conexao.imagem =
                    Some(ctx.load_texture("assistir", imagem, egui::TextureOptions::LINEAR));
            }
        }
    }

    fn tem_imagem(&self) -> bool {
        self.conexao.as_ref().is_some_and(|c| c.imagem.is_some())
    }

    fn atalhos(&mut self, ctx: &egui::Context) {
        // P liga e desliga o PiP, F a tela cheia, M o som; Esc sai do PiP ou da tela cheia.
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let tecla = |k| ctx.input(|i| i.key_pressed(k) && i.modifiers.is_none());
        if self.pip.is_some() {
            if tecla(egui::Key::Escape) || tecla(egui::Key::P) {
                self.sair_do_pip(ctx);
            }
        } else if tecla(egui::Key::P) && self.tem_imagem() {
            self.entrar_no_pip(ctx);
        } else if tecla(egui::Key::F) && self.tem_imagem() {
            self.definir_tela_cheia(ctx, !self.tela_cheia);
        } else if tecla(egui::Key::Escape) {
            self.definir_tela_cheia(ctx, false);
        }
        if tecla(egui::Key::M) && self.conexao.is_some() {
            self.definir_mudo(!self.mudo);
        }
    }

    fn definir_mudo(&mut self, mudo: bool) {
        self.mudo = mudo;
        self.aplicar_volume();
    }

    fn aplicar_volume(&self) {
        if let Some(conexao) = &self.conexao {
            conexao.reprodutor.definir_volume(self.volume_efetivo());
        }
    }

    /// Desenha a tela. Devolve `true` se a pessoa clicou em voltar.
    pub fn ui(&mut self, ui: &mut Ui) -> bool {
        let ctx = ui.ctx().clone();
        self.receber(&ctx);
        self.anotar_janela_normal(&ctx);
        self.atalhos(&ctx);
        let Some(estado) = self.conexao.as_ref().map(|c| c.recepcao.estado()) else {
            return self.convite(ui);
        };
        if self.so_video() {
            let janela = ui.max_rect();
            ui.painter().rect_filled(janela, 0, egui::Color32::BLACK);
            self.video(ui, janela, &estado);
            self.controles_flutuantes(&ctx);
            return false;
        }
        let area = ui.max_rect();
        let margem = if area.width() < 760.0 { 14.0 } else { 28.0 };
        let topo = area.with_max_y(area.top() + 56.0);
        let mut filho = ui.new_child(
            UiBuilder::new()
                .id_salt("topo")
                .max_rect(topo - Margin::symmetric(margem as i8, 8))
                .layout(Layout::top_down(Align::Min)),
        );
        let voltar = self.topo(&mut filho, &estado);
        let corpo = Rect::from_min_max(
            pos2(area.left() + margem, topo.bottom() + 4.0),
            area.max - egui::Vec2::splat(margem),
        );
        let v = atual();
        caixa(ui.painter(), corpo, &v.e.panel, &v);
        let linha = Stroke::new(1.0, v.linha());
        let mut resto = corpo;
        // Quem mais está vendo só aparece quando há mais alguém.
        if self.com_pessoas && estado.pessoas.len() > 1 {
            let lista = if corpo.width() < 700.0 {
                resto.max.y -= 110.0;
                ui.painter().hline(corpo.x_range(), resto.bottom(), linha);
                corpo.with_min_y(resto.bottom())
            } else {
                resto.max.x -= 200.0;
                ui.painter().vline(resto.right(), corpo.y_range(), linha);
                corpo.with_min_x(resto.right())
            };
            let mut filho = ui.new_child(
                UiBuilder::new()
                    .id_salt("pessoas")
                    .max_rect(lista.shrink(12.0)),
            );
            filho.set_clip_rect(lista);
            pessoas(&mut filho, &estado);
        }
        let barra = resto.with_min_y(resto.bottom() - 72.0);
        resto.max.y = barra.top();
        ui.painter().hline(resto.x_range(), resto.bottom(), linha);
        let mut filho = ui.new_child(
            UiBuilder::new()
                .id_salt("opcoes")
                .max_rect(barra.shrink(12.0))
                .layout(Layout::top_down(Align::Min)),
        );
        filho.set_clip_rect(barra);
        self.opcoes(&mut filho, &estado);
        let mut filho = ui.new_child(
            UiBuilder::new()
                .id_salt("video")
                .max_rect(resto.shrink(16.0))
                .layout(Layout::top_down(Align::Min)),
        );
        filho.set_clip_rect(resto);
        self.avisos(&mut filho, &estado);
        let lugar = filho.available_rect_before_wrap();
        self.video(&mut filho, lugar, &estado);
        if voltar {
            self.sair(&ctx);
        }
        voltar
    }

    /// Antes de conectar: o campo do convite e, se a última tentativa falhou, o motivo.
    fn convite(&mut self, ui: &mut Ui) -> bool {
        let mut voltar = false;
        let mut conectar = false;
        egui::Frame::new()
            .inner_margin(Margin::symmetric(28, 8))
            .show(ui, |ui| {
                voltar = Botao::icone(Icone::Voltar, t(T::Voltar))
                    .cara(Cara::Leve)
                    .mostrar(ui)
                    .clicked();
            });
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let largura = (ui.available_width() - 40.0).min(460.0);
                ui.add_space((ui.available_height() * 0.16).clamp(8.0, 120.0));
                ui.vertical_centered(|ui| {
                    ui.set_max_width(largura);
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        c::painel(ui, 24.0, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 12.0;
                            c::titulo(ui, t(T::Assistir));
                            c::apoio(ui, t(T::ColeOConvite));
                            let campo = ui.add(
                                egui::TextEdit::singleline(&mut self.convite)
                                    .desired_width(f32::INFINITY)
                                    .margin(Margin::symmetric(14, 11))
                                    .char_limit(200)
                                    .font(egui::TextStyle::Monospace)
                                    .hint_text("k7m2-q9xa-4rtz-p8wd-…"),
                            );
                            conectar =
                                campo.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            let largura = ui.available_width();
                            conectar |= Botao::novo(t(T::Conectar))
                                .cara(Cara::Primario)
                                .ativo(!self.convite.trim().is_empty())
                                .minimo(vec2(largura, 42.0))
                                .mostrar(ui)
                                .clicked();
                            let modo = self.perfil.borrow().configuracoes.descricao_do_modo();
                            c::apoio(ui, &tf(T::MesmoEncontro, &[("modo", &modo)]));
                        });
                        ui.add_space(12.0);
                        if let Some(fim) = self.fim.clone()
                            && erros::cartao(ui, &fim, Leitor::Assiste, None)
                        {
                            self.fim = None;
                        }
                    });
                });
            });
        if conectar {
            self.conectar(ui.ctx());
        }
        voltar
    }

    /// Voltar, de quem é a transmissão e os botões.
    fn topo(&mut self, ui: &mut Ui, estado: &EstadoRecepcao) -> bool {
        let estreita = ui.available_width() < 820.0;
        let com_imagem = self.tem_imagem();
        let mut voltar = false;
        let mut acao = None;
        let mut padroes = vec![if self.mudo || self.volume == 0.0 {
            Padrao::novo(Acao::Mudo, t(T::LigarSom), Icone::Mudo)
        } else {
            Padrao::novo(Acao::Mudo, t(T::TirarSom), Icone::Som)
        }];
        if estado.pessoas.len() > 1 {
            padroes.push(Padrao::novo(
                Acao::QuemAssiste,
                t(T::QuemAssiste),
                Icone::Pessoas,
            ));
        }
        if estado.permissao > Permissao::SoAssistir {
            padroes.push(
                Padrao::novo(
                    Acao::DesenharAssistindo,
                    t(if estado.permissao == Permissao::Desenhar {
                        T::Desenhar
                    } else {
                        T::DesenhoApontar
                    }),
                    Icone::Lapis,
                )
                .ligado(com_imagem),
            );
        }
        padroes.push(Padrao::novo(Acao::Pip, t(T::Pip), Icone::Pip).ligado(com_imagem));
        padroes.push(
            Padrao::novo(Acao::TelaCheia, t(T::TelaCheia), Icone::TelaCheia).ligado(com_imagem),
        );
        padroes.push(Padrao::novo(Acao::Sair, t(T::Sair), Icone::Parar).cara(Cara::Perigo));
        ui.horizontal(|ui| {
            voltar = Botao::icone(Icone::Voltar, t(T::Voltar))
                .cara(Cara::Leve)
                .mostrar(ui)
                .clicked();
            acao = botoes::barra(ui, &padroes, Lugar::Esquerda, estreita);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                acao = acao.or(botoes::barra(ui, &padroes, Lugar::Direita, estreita));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let v = atual();
                    let titulo = match (&estado.anfitriao, &estado.fase) {
                        (Some(p), FaseRecepcao::Conectada) => tf(T::StreamDe, &[("nome", &p.nome)]),
                        _ => t(T::Assistir).into(),
                    };
                    c::numa_linha(ui, &titulo, &v.e.heading, v.e.heading.tamanho, v.texto());
                });
            });
        });
        let ctx = ui.ctx().clone();
        match acao {
            Some(Acao::Mudo) => self.definir_mudo(!self.mudo),
            Some(Acao::QuemAssiste) => self.com_pessoas = !self.com_pessoas,
            Some(Acao::DesenharAssistindo) => self.desenhando = !self.desenhando,
            Some(Acao::Pip) => self.entrar_no_pip(&ctx),
            Some(Acao::TelaCheia) => self.definir_tela_cheia(&ctx, true),
            Some(Acao::Sair) => self.sair(&ctx),
            _ => {}
        }
        voltar
    }

    /// O que merece atenção: identidade estranha, sem sinal, problemas de som e de vídeo.
    fn avisos(&self, ui: &mut Ui, estado: &EstadoRecepcao) {
        let v = atual();
        let mut textos = Vec::new();
        if let Some(p) = &estado.anfitriao {
            let r = self.perfil.borrow().reconhecer(p);
            if r == Reconhecimento::NomeDeOutro {
                textos.push(format!(
                    "{} {}",
                    texto_do_reconhecimento(&r, &p.nome),
                    tf(T::Identidade, &[("codigo", &p.resumo)])
                ));
            }
        }
        if let Some(conexao) = &self.conexao {
            let som = conexao.reprodutor.estado();
            if let (Some(erro), true) = (&som.erro, som.recebendo) {
                textos.push(tf(T::ProblemaNoSom, &[("erro", erro)]));
            }
            if let Some(erro) = conexao.decodificador.estado().erro {
                textos.push(tf(T::ProblemaNoVideo, &[("erro", &erro)]));
            }
        }
        for texto in textos {
            c::cartao(ui, Some(v.alerta()), |ui| c::texto(ui, &texto));
        }
    }

    /// Resolução, volume e detalhes.
    fn opcoes(&mut self, ui: &mut Ui, estado: &EstadoRecepcao) {
        egui::ScrollArea::horizontal()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    self.opcao_de_resolucao(ui, estado);
                    let valor = if self.mudo {
                        t(T::SemSom).to_string()
                    } else {
                        format!("{:.0} %", self.volume * 100.0)
                    };
                    c::seletor(ui, t(T::Volume), &valor, 122.0, |ui| {
                        ui.set_width(260.0);
                        self.volume(ui);
                        c::apoio(ui, t(T::VolumeExplica));
                    });
                    self.detalhes(ui, estado);
                });
            });
    }

    fn opcao_de_resolucao(&mut self, ui: &mut Ui, estado: &EstadoRecepcao) {
        let vindo = estado.resolucao.map(Resolucao::nome);
        let valor = match (self.resolucao, vindo) {
            (None, Some(vindo)) => format!("{} ({vindo})", t(T::Automatica)),
            (None, None) => t(T::Automatica).into(),
            (Some(r), Some(vindo)) if estado.limitada && vindo != r.nome() => {
                format!("{} ({vindo})", r.nome())
            }
            (Some(r), _) => r.nome().into(),
        };
        c::seletor(ui, t(T::Resolucao), &valor, 178.0, |ui| {
            ui.set_width(240.0);
            let mut nova = None;
            if c::item(ui, t(T::Automatica), self.resolucao.is_none()).clicked() {
                nova = Some(None);
            }
            let maximo = estado.maximo.unwrap_or(Resolucao::P2160);
            for r in Resolucao::TODAS.into_iter().rev().filter(|r| *r <= maximo) {
                if c::item(ui, r.nome(), self.resolucao == Some(r)).clicked() {
                    nova = Some(Some(r));
                }
            }
            c::apoio(ui, t(T::ResolucaoExplica));
            if estado.limitada {
                c::alerta(ui, t(T::ResolucaoLimitada));
            }
            if let Some(nova) = nova {
                self.resolucao = nova;
                if let Some(conexao) = &self.conexao {
                    conexao.recepcao.escolher_resolucao(nova);
                }
            }
        });
    }

    /// Controle do volume, até 500 %.
    fn volume(&mut self, ui: &mut Ui) {
        let mut porcento = self.volume * 100.0;
        let maximo = stream_audio::GANHO_MAXIMO * 100.0;
        let r = c::deslizador(ui, &mut porcento, 0.0..=maximo, 5.0, " %");
        if r.changed() {
            self.volume = porcento / 100.0;
            self.mudo = false;
            self.aplicar_volume();
        }
        // Lembra o volume ao soltar o controle (não a cada passo do arraste).
        if r.drag_stopped() || (r.changed() && !r.dragged()) {
            let mut perfil = self.perfil.borrow_mut();
            perfil.configuracoes.volume_ao_assistir = porcento.round() as u16;
            perfil.salvar_configuracoes();
        }
    }

    fn detalhes(&self, ui: &mut Ui, estado: &EstadoRecepcao) {
        let Some(conexao) = &self.conexao else { return };
        let resposta = Botao::icone(Icone::Info, t(T::Detalhes))
            .minimo(vec2(48.0, 48.0))
            .mostrar(ui);
        egui::Popup::menu(&resposta)
            .layout(egui::Layout::top_down(egui::Align::Min))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(330.0);
                c::subtitulo(ui, t(T::Detalhes));
                if let Some(p) = &estado.anfitriao {
                    let r = self.perfil.borrow().reconhecer(p);
                    c::texto(
                        ui,
                        &format!("{} · {}", p.nome, texto_do_reconhecimento(&r, &p.nome)),
                    );
                    c::apoio(ui, &tf(T::Identidade, &[("codigo", &p.resumo)]));
                }
                if let Some(codigo) = &estado.codigo_seguranca {
                    c::texto(ui, &tf(T::CodigoDeSeguranca, &[("codigo", codigo)]));
                    c::apoio(ui, t(T::CodigoExplica));
                }
                let d = conexao.decodificador.estado();
                let mut partes = Vec::new();
                if d.largura > 0 {
                    partes.push(format!("{} × {}", d.largura, d.altura));
                }
                if let Some(codec) = d.codec {
                    partes.push(codec.nome().to_string());
                }
                partes.push(tf(
                    T::QuadrosPorSegundo,
                    &[("n", &format!("{:.0}", conexao.medidor.por_segundo()))],
                ));
                partes.push(megabits(conexao.taxa.bits_por_segundo));
                c::apoio(ui, &partes.join(" · "));
                if d.decodificador.is_some() {
                    c::apoio(
                        ui,
                        t(if d.na_placa {
                            T::NaPlaca
                        } else {
                            T::NoProcessador
                        }),
                    );
                }
                let som = conexao.reprodutor.estado();
                c::apoio(
                    ui,
                    &match (som.recebendo, som.atraso_ms) {
                        (true, Some(ms)) => tf(T::SomJunto, &[("ms", &format!("{ms:.0}"))]),
                        (true, None) => t(T::Som).into(),
                        (false, _) => t(T::SemSom).into(),
                    },
                );
            });
    }

    /// Som e saída, no PiP e na tela cheia, enquanto o mouse se mexe.
    fn controles_flutuantes(&mut self, ctx: &egui::Context) {
        let (dentro, parado) = ctx.input(|i| {
            (
                i.pointer.hover_pos().is_some(),
                i.pointer.time_since_last_movement(),
            )
        });
        if !dentro || (self.tela_cheia && parado > CONTROLES_VISIVEIS) {
            if self.tela_cheia && dentro {
                ctx.set_cursor_icon(egui::CursorIcon::None);
            }
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(500));
        let largura = ctx.content_rect().width();
        let mut voltar = false;
        egui::Area::new(egui::Id::unique("controles_do_video"))
            .anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -10.0))
            .order(egui::Order::Foreground)
            .movable(false)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(cor(atual().painel()).gamma_multiply(0.92))
                    .corner_radius(12)
                    .inner_margin(6)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (icone, nome) = if self.mudo || self.volume == 0.0 {
                                (Icone::Mudo, T::LigarSom)
                            } else {
                                (Icone::Som, T::TirarSom)
                            };
                            if Botao::icone(icone, t(nome))
                                .cara(Cara::Leve)
                                .mostrar(ui)
                                .clicked()
                            {
                                self.definir_mudo(!self.mudo);
                            }
                            ui.allocate_ui(
                                vec2((largura - 110.0).clamp(110.0, 240.0), 30.0),
                                |ui| self.volume(ui),
                            );
                            voltar = Botao::icone(Icone::Janela, t(T::VoltarAJanela))
                                .cara(Cara::Leve)
                                .mostrar(ui)
                                .clicked();
                        });
                    });
            });
        if voltar {
            self.sair_do_pip(ctx);
            self.definir_tela_cheia(ctx, false);
        }
    }

    fn video(&mut self, ui: &mut Ui, area: Rect, estado: &EstadoRecepcao) {
        let ctx = ui.ctx().clone();
        let v = atual();
        let textura = self
            .conexao
            .as_ref()
            .and_then(|c| c.imagem.clone())
            .filter(|_| estado.fase == FaseRecepcao::Conectada);
        // Pausada ou parada: nunca a última imagem congelada, que pareceria ao vivo.
        let fora_do_ar = match estado.imagem {
            SituacaoDaImagem::Ativa => None,
            SituacaoDaImagem::Pausada => Some(T::TransmissaoPausada),
            SituacaoDaImagem::Parada => Some(T::ImagemParada),
        };
        let conectada = estado.fase == FaseRecepcao::Conectada;
        let imagem = match (&textura, fora_do_ar) {
            (Some(textura), None) => {
                let imagem = encaixar(area, textura.resolution_vec2());
                pintar_imagem(ui, textura, imagem, 255);
                Some(imagem)
            }
            (_, Some(texto)) if conectada => {
                let tamanho = textura
                    .as_ref()
                    .map_or(vec2(16.0, 9.0), egui::TextureHandle::resolution_vec2);
                let preto = encaixar(area, tamanho);
                ui.painter().rect_filled(
                    preto,
                    v.e.video.raio.min(40.0) as u8,
                    egui::Color32::BLACK,
                );
                let job = crate::visual::trabalho(
                    t(texto),
                    &v.e.heading,
                    v.e.heading.tamanho,
                    egui::Color32::WHITE,
                );
                let galera = ui.painter().layout_job(job);
                ui.painter().galley(
                    preto.center() - galera.size() / 2.0,
                    galera,
                    egui::Color32::WHITE,
                );
                None
            }
            _ => {
                self.esperando(ui, area, estado);
                None
            }
        };
        if let Some(imagem) = imagem
            && estado.sem_sinal
        {
            etiqueta(ui, imagem, t(T::SemSinalExplica), v.alerta());
        }
        if self.pip.is_some() {
            // Arrastar em qualquer lugar move a janela; duplo clique volta ao normal.
            let fundo = ui.interact(area, egui::Id::unique("pip_video"), Sense::click_and_drag());
            if fundo.double_clicked() {
                self.sair_do_pip(&ctx);
            } else if fundo.drag_started_by(egui::PointerButton::Primary) {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            pip::alcas_de_redimensionar(ui, area);
        }
        let Some(imagem) = imagem else { return };
        let Some(conexao) = &self.conexao else { return };
        let lousa = conexao.recepcao.lousa();
        desenho::pintar(ui.painter(), imagem, &lousa);
        if self.pip.is_some() {
            return;
        }
        if self.desenhando && estado.permissao > Permissao::SoAssistir {
            let mut filho = ui.new_child(
                UiBuilder::new()
                    .id_salt("ferramentas")
                    .max_rect(area.with_max_x(area.left() + 44.0))
                    .layout(Layout::top_down(Align::Min)),
            );
            let mut comandos = egui::Frame::new()
                .fill(cor(v.botao()))
                .corner_radius(12)
                .inner_margin(5)
                .show(&mut filho, |ui| {
                    self.prancheta
                        .barra(ui, estado.permissao, false, area.height() - 10.0)
                })
                .inner;
            let quadro = conexao.quadro.load(Ordering::Relaxed);
            comandos.extend(self.prancheta.usar(
                ui,
                imagem,
                estado.permissao,
                &lousa,
                (estado.voce, false),
                quadro,
            ));
            let nome = self.perfil.borrow().configuracoes.nome.clone();
            for comando in comandos {
                conexao.recepcao.desenhar(&nome, comando);
            }
        } else {
            let resposta = ui.interact(imagem, egui::Id::unique("video"), Sense::click());
            if resposta.double_clicked() {
                let ligada = !self.tela_cheia;
                self.definir_tela_cheia(&ctx, ligada);
            }
        }
    }

    /// O que está acontecendo enquanto não há imagem.
    fn esperando(&self, ui: &mut Ui, area: Rect, estado: &EstadoRecepcao) {
        let nome = estado
            .anfitriao
            .as_ref()
            .map(|p| p.nome.clone())
            .unwrap_or_default();
        let texto = match &estado.fase {
            FaseRecepcao::Procurando if estado.encontro.conectados == 0 => {
                t(T::ChegandoAoEncontro).to_string()
            }
            FaseRecepcao::Procurando => t(T::Procurando).into(),
            FaseRecepcao::Esperando => tf(T::EsperandoAprovar, &[("nome", &nome)]),
            FaseRecepcao::Conectando => tf(T::AprovadoPor, &[("nome", &nome)]),
            _ => t(T::EsperandoImagem).into(),
        };
        no_meio(ui, area, &texto);
        ui.put(
            Rect::from_center_size(area.center() - vec2(0.0, 34.0), vec2(24.0, 24.0)),
            egui::Spinner::new().color(atual().apagado()),
        );
    }
}

/// Todos os que estão assistindo, com "você" ao lado do nome desta pessoa.
fn pessoas(ui: &mut Ui, estado: &EstadoRecepcao) {
    let v = atual();
    c::subtitulo(ui, t(T::QuemAssiste));
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for p in &estado.pessoas {
                ui.horizontal(|ui| {
                    c::icone(ui, Icone::Pessoa, 16.0, v.apagado());
                    let nome = if p.id == estado.voce {
                        format!("{} ({})", p.nome, t(T::Voce))
                    } else {
                        p.nome.clone()
                    };
                    c::numa_linha(ui, &nome, &v.e.text, v.e.text.tamanho, v.texto())
                        .on_hover_text(tf(T::Identidade, &[("codigo", &p.resumo)]));
                });
            }
        });
}

/// Área útil (sem a barra de tarefas) do monitor onde está a janela, em pontos. Se o sistema
/// não disser, usa o tamanho do monitor a partir do canto da tela.
pub fn area_util_do_monitor(
    ctx: &egui::Context,
    janela: Option<Rect>,
    monitor: Option<egui::Vec2>,
) -> Option<Rect> {
    // Pixels por ponto da janela: os monitores 4K costumam ter escala de 150 % ou mais.
    let ppp = ctx.pixels_per_point();
    if let Some(janela) = janela {
        let centro = janela.center().to_vec2() * ppp;
        if let Some(a) =
            stream_capture::area_util_do_monitor(centro.x.round() as i32, centro.y.round() as i32)
        {
            return Some(Rect::from_min_max(
                pos2(a.esquerda as f32 / ppp, a.topo as f32 / ppp),
                pos2(a.direita as f32 / ppp, a.baixo as f32 / ppp),
            ));
        }
    }
    monitor.map(|tamanho| Rect::from_min_size(egui::Pos2::ZERO, tamanho))
}
