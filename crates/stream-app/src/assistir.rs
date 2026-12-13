//! Tela "Assistir": colar o convite de uma transmissão, esperar quem transmite aprovar,
//! conectar direto no PC dele e ver a tela e ouvir o som (sincronizado com a imagem).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui;
use stream_audio::Reprodutor;
use stream_decode::Decodificador;
use stream_net::{FaseRecepcao, Recepcao};

use crate::perfil::{Perfil, Reconhecimento, texto_do_reconhecimento};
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
        }
    }

    fn conectar(&mut self, ctx: &egui::Context) {
        self.sair();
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
        let conexao = self.perfil.borrow().conexao();
        let ao_receber = Box::new(move |q: stream_net::QuadroRecebido| {
            // O som usa a chegada de cada quadro para sair junto com a imagem.
            r_video.video_chegou(q.tempo_100ns, q.chegada);
            d.enviar(q.dados);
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

    fn sair(&mut self) {
        self.conexao = None;
        self.definir_tela_cheia(None, false);
    }

    fn definir_tela_cheia(&mut self, ctx: Option<&egui::Context>, ligada: bool) {
        if self.tela_cheia != ligada {
            self.tela_cheia = ligada;
            if let Some(ctx) = ctx {
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(ligada));
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) -> Acao {
        let ctx = ui.ctx().clone();
        // Atualiza os números mesmo com a imagem parada.
        ctx.request_repaint_after(Duration::from_millis(250));
        self.atualizar(&ctx);

        if self.tela_cheia && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.definir_tela_cheia(Some(&ctx), false);
        }

        let mut acao = Acao::Nenhuma;
        if !self.tela_cheia {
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
        if matches!(acao, Acao::Voltar) {
            self.sair();
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
        acao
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
            self.sair();
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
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
                    self.sair();
                }
                if self.conexao.as_ref().is_some_and(|c| c.imagem.is_some())
                    && ui
                        .button("Tela cheia")
                        .on_hover_text("Esc para sair da tela cheia.")
                        .clicked()
                {
                    self.definir_tela_cheia(Some(ctx), true);
                }
                ui.add_space(8.0);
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
            } else if ui.button("Conectar").clicked() || enter {
                self.conectar(ctx);
            }
        });
        acao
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
        let espaco = ui.available_size();
        let tamanho = textura.resolution_vec2();
        let escala = (espaco.x / tamanho.x).min(espaco.y / tamanho.y);
        let resposta = ui
            .centered_and_justified(|ui| {
                ui.add(
                    egui::Image::new(egui::load::SizedTexture::new(
                        textura.id(),
                        tamanho * escala,
                    ))
                    .sense(egui::Sense::click()),
                )
            })
            .inner;
        if resposta.double_clicked() {
            let ligada = !self.tela_cheia;
            self.definir_tela_cheia(Some(ctx), ligada);
        }
    }
}

fn primeira_maiuscula(texto: &str) -> String {
    let mut letras = texto.chars();
    match letras.next() {
        Some(p) => p.to_uppercase().chain(letras).collect::<String>() + ".",
        None => String::new(),
    }
}
