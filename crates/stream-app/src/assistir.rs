//! Tela "Assistir": digitar o código de uma transmissão, conectar direto no PC de quem
//! transmite e ver a tela dele.

use std::sync::Arc;
use std::time::Duration;

use eframe::egui;
use stream_decode::Decodificador;
use stream_net::{FaseRecepcao, PORTA_PADRAO, Recepcao};

use crate::transmitir::{Acao, MedidaDeTaxa, Medidor, megabits};

pub struct Assistir {
    codigo: String,
    conexao: Option<Conexao>,
    /// Erro ao conectar ou motivo do fim da última conexão.
    aviso: Option<String>,
    tela_cheia: bool,
}

/// Uma conexão aberta e o decodificador do vídeo dela.
struct Conexao {
    // A recepção vem antes do decodificador: ao fechar, para primeiro de receber quadros.
    recepcao: Recepcao,
    decodificador: Arc<Decodificador>,
    imagem: Option<egui::TextureHandle>,
    medidor: Medidor,
    taxa: MedidaDeTaxa,
}

impl Assistir {
    pub fn new() -> Self {
        Self {
            codigo: format!("127.0.0.1:{PORTA_PADRAO}"),
            conexao: None,
            aviso: None,
            tela_cheia: false,
        }
    }

    fn conectar(&mut self, ctx: &egui::Context) {
        self.sair();
        let ctx_decodificador = ctx.clone();
        let decodificador = Arc::new(Decodificador::novo(Arc::new(move || {
            ctx_decodificador.request_repaint();
        })));
        let d = Arc::clone(&decodificador);
        match Recepcao::conectar(&self.codigo, Box::new(move |q| d.enviar(q.dados))) {
            Ok(recepcao) => {
                self.aviso = None;
                self.conexao = Some(Conexao {
                    recepcao,
                    decodificador,
                    imagem: None,
                    medidor: Medidor::default(),
                    taxa: MedidaDeTaxa::default(),
                });
            }
            Err(e) => self.aviso = Some(primeira_maiuscula(&e.to_string())),
        }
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
            let imagem = egui::ColorImage::from_rgba_unmultiplied(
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
            ui.label("Código da transmissão:");
            let conectado = self.conexao.is_some();
            let campo = ui.add_enabled(
                !conectado,
                egui::TextEdit::singleline(&mut self.codigo)
                    .desired_width(190.0)
                    .hint_text(format!("ex.: 192.168.0.10:{PORTA_PADRAO}")),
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
        let Some(conexao) = &self.conexao else {
            if self.aviso.is_none() {
                ui.weak(
                    "Peça o código a quem está transmitindo (aparece na tela Transmitir) e \
                     clique em Conectar. No mesmo PC, use o código 127.0.0.1.",
                );
            }
            return;
        };
        let estado = conexao.recepcao.estado();
        match estado.fase {
            FaseRecepcao::Conectando => {
                ui.weak(format!("Conectando a {}…", estado.endereco));
            }
            FaseRecepcao::Conectada | FaseRecepcao::Encerrada(_) => {
                let decodificador = conexao.decodificador.estado();
                let mut partes = vec!["Conexão direta e cifrada (DTLS-SRTP)".to_string()];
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
            let texto = match &self.conexao {
                Some(c) if c.recepcao.estado().fase == FaseRecepcao::Conectada => {
                    "Conectado. Esperando a primeira imagem…"
                }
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
