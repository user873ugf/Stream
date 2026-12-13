//! Tela "Assistir": colar o convite de uma transmissão, esperar quem transmite aprovar,
//! conectar direto no PC dele e ver a tela e ouvir o som (sincronizado com a imagem).
//! O vídeo pode ir para tela cheia ou para picture-in-picture (janela pequena sempre por cima).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui;
use stream_audio::Reprodutor;
use stream_decode::Decodificador;
use stream_net::{FaseRecepcao, Recepcao};

use crate::perfil::{Perfil, Reconhecimento, texto_do_reconhecimento};
use crate::pip::{self, JanelaAnterior};
use crate::transmitir::{Acao, MedidaDeTaxa, Medidor, megabits, texto_da_situacao};

pub struct Assistir {
    perfil: Rc<RefCell<Perfil>>,
    convite: String,
    conexao: Option<Conexao>,
    /// Erro ao conectar ou motivo do fim da última conexão.
    aviso: Option<String>,
    tela_cheia: bool,
    /// Volume do som (0 a 5 = 500 %), guardado entre conexões e no perfil.
    volume: f32,
    mudo: bool,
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
    imagem: Option<egui::TextureHandle>,
    medidor: Medidor,
    taxa: MedidaDeTaxa,
    /// Quem transmite já foi guardado nas pessoas conhecidas.
    lembrado: bool,
}

impl Assistir {
    pub fn new(perfil: Rc<RefCell<Perfil>>) -> Self {
        let volume = f32::from(perfil.borrow().configuracoes.volume_ao_assistir) / 100.0;
        Self {
            perfil,
            convite: String::new(),
            conexao: None,
            aviso: None,
            tela_cheia: false,
            volume: volume.clamp(0.0, stream_audio::GANHO_MAXIMO),
            mudo: false,
            pip: None,
            janela_normal: None,
            esperar_janela: 0,
        }
    }

    fn conectar(&mut self, ctx: &egui::Context) {
        self.sair(ctx);
        let ctx_decodificador = ctx.clone();
        let decodificador = Arc::new(Decodificador::novo(Arc::new(move || {
            ctx_decodificador.request_repaint();
        })));
        let reprodutor = Arc::new(Reprodutor::novo());
        reprodutor.definir_volume(self.volume_efetivo());
        let (d, r_video, r_som) = (
            Arc::clone(&decodificador),
            Arc::clone(&reprodutor),
            Arc::clone(&reprodutor),
        );
        let mut conexao = self.perfil.borrow().conexao();
        conexao.codecs = stream_decode::codecs_suportados();
        let ao_receber = Box::new(move |q: stream_net::QuadroRecebido| {
            // O som usa a chegada de cada quadro para sair junto com a imagem.
            r_video.video_chegou(q.tempo_100ns, q.chegada);
            d.enviar(q.codec, q.dados);
        });
        let ao_receber_som = Box::new(move |s: stream_net::SomRecebido| {
            r_som.som_chegou(&s.dados, s.tempo_100ns, s.chegada);
        });
        match Recepcao::conectar_com_som(&self.convite, conexao, ao_receber, ao_receber_som) {
            Ok(recepcao) => {
                self.aviso = None;
                self.conexao = Some(Conexao {
                    recepcao,
                    decodificador,
                    reprodutor,
                    imagem: None,
                    medidor: Medidor::default(),
                    taxa: MedidaDeTaxa::default(),
                    lembrado: false,
                });
            }
            Err(e) => self.aviso = Some(primeira_maiuscula(&e.to_string())),
        }
    }

    fn volume_efetivo(&self) -> f32 {
        if self.mudo { 0.0 } else { self.volume }
    }

    /// Fecha a conexão e devolve a janela ao normal (sem PiP nem tela cheia).
    fn sair(&mut self, ctx: &egui::Context) {
        self.conexao = None;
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
        ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(false));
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
        ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(true));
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

    pub fn ui(&mut self, ui: &mut egui::Ui) -> Acao {
        let ctx = ui.ctx().clone();
        // Atualiza os números mesmo com a imagem parada.
        ctx.request_repaint_after(Duration::from_millis(250));
        self.atualizar(&ctx);
        self.anotar_janela_normal(&ctx);

        // P liga e desliga o PiP; Esc sai do PiP ou da tela cheia.
        let (esc, tecla_p) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::Escape),
                i.key_pressed(egui::Key::P),
            )
        });
        let tecla_p = tecla_p && !ctx.egui_wants_keyboard_input();
        if self.pip.is_some() {
            if esc || tecla_p {
                self.sair_do_pip(&ctx);
            }
        } else if tecla_p && self.tem_imagem() {
            self.entrar_no_pip(&ctx);
        } else if self.tela_cheia && esc {
            self.definir_tela_cheia(&ctx, false);
        }

        let mut acao = Acao::Nenhuma;
        if !self.tela_cheia && self.pip.is_none() {
            egui::Panel::top("assistir_topo").show(ui, |ui| {
                ui.add_space(6.0);
                acao = self.barra(ui, &ctx);
                ui.add_space(4.0);
                self.linha_de_estado(ui);
                ui.add_space(4.0);
            });
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(egui::Color32::BLACK))
            .show(ui, |ui| self.video(ui, &ctx));
        if self.pip.is_some() {
            self.controles_do_pip(&ctx);
        }
        if matches!(acao, Acao::Voltar) {
            self.sair(&ctx);
        }
        acao
    }

    fn tem_imagem(&self) -> bool {
        self.conexao.as_ref().is_some_and(|c| c.imagem.is_some())
    }

    /// Pega a imagem nova, repassa pedidos de quadro-chave e vê se a conexão acabou.
    fn atualizar(&mut self, ctx: &egui::Context) {
        let Some(conexao) = &mut self.conexao else {
            return;
        };
        if conexao.decodificador.precisa_quadro_chave() {
            conexao.recepcao.pedir_quadro_chave();
        }
        if let Some(quadro) = conexao.decodificador.ultimo_quadro() {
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
            self.aviso = Some(format!("Conexão encerrada: {motivo}."));
            self.sair(ctx);
        }
    }

    fn barra(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) -> Acao {
        let mut acao = Acao::Nenhuma;
        ui.horizontal(|ui| {
            if ui.button("← Voltar").clicked() {
                acao = Acao::Voltar;
            }
            ui.add_space(8.0);
            ui.label("Convite:");
            let conectado = self.conexao.is_some();
            let campo = ui.add_enabled(
                !conectado,
                egui::TextEdit::singleline(&mut self.convite)
                    .desired_width(190.0)
                    .font(egui::TextStyle::Monospace)
                    .hint_text("ex.: k7m2-q9xa-4rtz-p8wd"),
            );
            let enter = campo.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if conectado {
                if ui.button("Sair").clicked() {
                    self.sair(ctx);
                }
                if self.tem_imagem() {
                    if ui
                        .button("Tela cheia")
                        .on_hover_text("Esc para sair da tela cheia.")
                        .clicked()
                    {
                        self.definir_tela_cheia(ctx, true);
                    }
                    if ui
                        .button("PiP")
                        .on_hover_text(
                            "Picture-in-picture: o vídeo numa janela pequena, sempre por cima \
                             das outras (atalho P). Arraste para mover, puxe as bordas para \
                             mudar o tamanho; P, Esc ou duplo clique voltam ao normal.",
                        )
                        .clicked()
                    {
                        self.entrar_no_pip(ctx);
                    }
                }
                ui.add_space(8.0);
                self.controles_de_som(ui);
            } else if ui.button("Conectar").clicked() || enter {
                self.conectar(ctx);
            }
        });
        acao
    }

    /// Botão de mudo, volume (até 500 %) e a porcentagem; usado na barra e no PiP.
    fn controles_de_som(&mut self, ui: &mut egui::Ui) {
        let icone = if self.mudo || self.volume == 0.0 {
            "🔇"
        } else {
            "🔊"
        };
        let mut mudou = false;
        if ui
            .button(icone)
            .on_hover_text(if self.mudo {
                "Ligar o som"
            } else {
                "Tirar o som"
            })
            .clicked()
        {
            self.mudo = !self.mudo;
            mudou = true;
        }
        let resposta = ui
            .add(
                egui::Slider::new(&mut self.volume, 0.0..=stream_audio::GANHO_MAXIMO)
                    .show_value(false)
                    .trailing_fill(true),
            )
            .on_hover_text(
                "Volume do som da transmissão, até 500 %. Acima de 100 % um limitador \
                         evita estourar.",
            );
        mudou |= resposta.changed();
        let porcento = (self.volume * 100.0).round();
        if porcento > 100.0 {
            ui.colored_label(ui.visuals().warn_fg_color, format!("{porcento:.0} %"));
        } else {
            ui.weak(format!("{porcento:.0} %"));
        }
        // Lembra o volume ao soltar o controle (não a cada passo do arraste).
        if resposta.drag_stopped() || (resposta.changed() && !resposta.dragged()) {
            let mut perfil = self.perfil.borrow_mut();
            perfil.configuracoes.volume_ao_assistir = porcento as u16;
            perfil.salvar_configuracoes();
        }
        if mudou && let Some(conexao) = &self.conexao {
            conexao.reprodutor.definir_volume(self.volume_efetivo());
        }
    }

    /// No PiP, com o mouse sobre a janela: som e o botão de voltar ao normal.
    fn controles_do_pip(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.pointer.hover_pos()).is_none() {
            return;
        }
        let largura = ctx.content_rect().width();
        let mut voltar = false;
        egui::Area::new(egui::Id::unique("pip_controles"))
            .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -8.0))
            .order(egui::Order::Foreground)
            .movable(false)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .fill(egui::Color32::from_black_alpha(200))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().slider_width = (largura - 200.0).clamp(40.0, 160.0);
                            self.controles_de_som(ui);
                            voltar = ui
                                .button("Sair do PiP")
                                .on_hover_text("Volta ao normal (P, Esc ou duplo clique).")
                                .clicked();
                        });
                    });
            });
        if voltar {
            self.sair_do_pip(ctx);
        }
    }

    fn linha_de_estado(&self, ui: &mut egui::Ui) {
        if let Some(aviso) = &self.aviso {
            ui.colored_label(ui.visuals().warn_fg_color, aviso);
        }
        let modo = self.perfil.borrow().configuracoes.descricao_do_modo();
        let Some(conexao) = &self.conexao else {
            if self.aviso.is_none() {
                ui.weak(format!(
                    "Peça o convite a quem está transmitindo (aparece na tela Transmitir), cole \
                     aqui e clique em Conectar. Modo de encontro: {modo} (os dois precisam usar \
                     o mesmo; mude em Configurações)."
                ));
            }
            return;
        };
        let estado = conexao.recepcao.estado();
        let quem = estado.anfitriao.as_ref().map(|p| {
            let reconhecimento = self.perfil.borrow().reconhecer(p);
            (
                format!("{} (identidade {})", p.nome, p.resumo),
                texto_do_reconhecimento(&reconhecimento, &p.nome),
                reconhecimento == Reconhecimento::NomeDeOutro,
            )
        });
        match estado.fase {
            FaseRecepcao::Procurando => {
                ui.weak(format!(
                    "Procurando a transmissão… ({})",
                    texto_da_situacao(&estado.encontro, &modo)
                ));
            }
            FaseRecepcao::Esperando | FaseRecepcao::Conectando => {
                let (quem, reconhecimento, alerta) = quem.unwrap_or_default();
                ui.horizontal_wrapped(|ui| {
                    ui.label(if estado.fase == FaseRecepcao::Esperando {
                        format!("Na sala de espera: esperando {quem} aprovar")
                    } else {
                        format!("Aprovado por {quem}. Abrindo a conexão direta…")
                    });
                    if alerta {
                        ui.colored_label(ui.visuals().warn_fg_color, reconhecimento);
                    } else {
                        ui.weak(format!("· {reconhecimento}"));
                    }
                });
            }
            FaseRecepcao::Conectada | FaseRecepcao::Encerrada(_) => {
                let decodificador = conexao.decodificador.estado();
                let mut partes = Vec::new();
                if let Some((quem, _, _)) = &quem {
                    partes.push(format!("Transmissão de {quem}"));
                }
                partes.push("conexão direta e cifrada (DTLS-SRTP)".to_string());
                if let Some(codigo) = &estado.codigo_seguranca {
                    partes.push(format!("código de segurança {codigo}"));
                }
                if decodificador.largura > 0 {
                    partes.push(format!(
                        "{} × {}",
                        decodificador.largura, decodificador.altura
                    ));
                }
                if let Some(codec) = decodificador.codec {
                    partes.push(codec.nome().to_string());
                }
                partes.push(format!("{:.0} quadros/s", conexao.medidor.por_segundo()));
                let som = conexao.reprodutor.estado();
                partes.push(match (&som.erro, som.recebendo, som.atraso_ms) {
                    (Some(_), true, _) => "som chegando, mas sem caixa de som".into(),
                    (None, true, Some(espera)) => {
                        format!("som sincronizado (espera {espera:.0} ms)")
                    }
                    (None, true, None) => "som chegando".into(),
                    (_, false, _) => "sem som".into(),
                });
                partes.push(megabits(conexao.taxa.bits_por_segundo));
                if decodificador.na_placa {
                    partes.push("decodificando na placa de vídeo".into());
                } else if decodificador.decodificador.is_some() {
                    partes.push("decodificando no processador".into());
                }
                ui.add(egui::Label::new(partes.join(" · ")).truncate())
                    .on_hover_text(
                        "O código de segurança tem que ser igual ao que aparece para quem \
                         transmite. Se for diferente, alguém pode estar no meio da conexão.",
                    );
                if let Some((_, reconhecimento, true)) = &quem {
                    ui.colored_label(ui.visuals().warn_fg_color, reconhecimento);
                }
                if let (Some(erro), true) = (&som.erro, som.recebendo) {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        format!("Problema com o som: {erro}."),
                    );
                }
                if let Some(erro) = &decodificador.erro {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        format!("Problema ao decodificar: {erro}."),
                    );
                }
            }
        }
    }

    fn video(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let textura = self.conexao.as_ref().and_then(|c| c.imagem.as_ref());
        let Some(textura) = textura else {
            let texto = match self.conexao.as_ref().map(|c| c.recepcao.estado().fase) {
                Some(FaseRecepcao::Conectada) => "Conectado. Esperando a primeira imagem…",
                Some(FaseRecepcao::Esperando) => "Esperando quem transmite aprovar a sua entrada…",
                Some(_) => "Conectando…",
                None => "",
            };
            ui.centered_and_justified(|ui| {
                ui.label(egui::RichText::new(texto).color(egui::Color32::GRAY));
            });
            return;
        };
        let no_pip = self.pip.is_some();
        let janela = ui.max_rect();
        let espaco = ui.available_size();
        let tamanho = textura.resolution_vec2();
        let escala = (espaco.x / tamanho.x).min(espaco.y / tamanho.y);
        // No PiP quem recebe os cliques é a janela toda (faixas pretas incluídas), logo abaixo.
        let sentido = if no_pip {
            egui::Sense::hover()
        } else {
            egui::Sense::click()
        };
        let resposta = ui
            .centered_and_justified(|ui| {
                ui.add(
                    egui::Image::new(egui::load::SizedTexture::new(
                        textura.id(),
                        tamanho * escala,
                    ))
                    .sense(sentido),
                )
            })
            .inner;
        if no_pip {
            // Arrastar em qualquer lugar move a janela; duplo clique volta ao normal.
            let fundo = ui.interact(
                janela,
                egui::Id::unique("pip_video"),
                egui::Sense::click_and_drag(),
            );
            if fundo.double_clicked() {
                self.sair_do_pip(ctx);
            } else if fundo.drag_started_by(egui::PointerButton::Primary) {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            pip::alcas_de_redimensionar(ui, janela);
        } else if resposta.double_clicked() {
            let ligada = !self.tela_cheia;
            self.definir_tela_cheia(ctx, ligada);
        }
    }
}

/// Área útil (sem a barra de tarefas) do monitor onde está a janela, em pontos. Se o sistema
/// não disser, usa o tamanho do monitor a partir do canto da tela.
fn area_util_do_monitor(
    ctx: &egui::Context,
    janela: Option<egui::Rect>,
    monitor: Option<egui::Vec2>,
) -> Option<egui::Rect> {
    // Pixels por ponto da janela: os monitores 4K costumam ter escala de 150 % ou mais.
    let ppp = ctx.pixels_per_point();
    if let Some(janela) = janela {
        let centro = janela.center().to_vec2() * ppp;
        if let Some(a) =
            stream_capture::area_util_do_monitor(centro.x.round() as i32, centro.y.round() as i32)
        {
            return Some(egui::Rect::from_min_max(
                egui::pos2(a.esquerda as f32 / ppp, a.topo as f32 / ppp),
                egui::pos2(a.direita as f32 / ppp, a.baixo as f32 / ppp),
            ));
        }
    }
    monitor.map(|tamanho| egui::Rect::from_min_size(egui::Pos2::ZERO, tamanho))
}

fn primeira_maiuscula(texto: &str) -> String {
    let mut letras = texto.chars();
    match letras.next() {
        Some(p) => p.to_uppercase().chain(letras).collect::<String>() + ".",
        None => String::new(),
    }
}
