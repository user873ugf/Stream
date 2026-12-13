//! Tela "Transmitir": escolher o monitor ou a janela e ver a prévia ao vivo.
//!
//! Nesta fase a imagem só aparece aqui, no próprio app; o envio para os amigos chega
//! nas próximas fases.

use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
use stream_capture::{Captura, ErroCaptura, Fonte, FonteId, Opcoes};

/// O que a tela pede para o app fazer depois de desenhar.
pub enum Acao {
    Nenhuma,
    Voltar,
}

pub struct Transmitir {
    fontes: Result<Vec<Fonte>, ErroCaptura>,
    /// Fonte em captura e o nome dela (guardado porque a lista pode mudar).
    atual: Option<(FonteId, String)>,
    captura: Option<Captura>,
    previa: Option<egui::TextureHandle>,
    /// Tamanho real da fonte em pixels.
    resolucao: (u32, u32),
    erro: Option<String>,
    medidor: Medidor,
}

impl Transmitir {
    pub fn new() -> Self {
        Self {
            fontes: stream_capture::listar_fontes(),
            atual: None,
            captura: None,
            previa: None,
            resolucao: (0, 0),
            erro: None,
            medidor: Medidor::default(),
        }
    }

    fn atualizar_lista(&mut self) {
        self.fontes = stream_capture::listar_fontes();
    }

    fn iniciar(&mut self, ctx: &egui::Context, fonte: &Fonte) {
        // Para a captura anterior antes de abrir outra.
        self.parar();
        let ctx = ctx.clone();
        let ao_chegar = Arc::new(move || ctx.request_repaint());
        match Captura::iniciar(fonte.id, Opcoes::default(), ao_chegar, None) {
            Ok(captura) => {
                self.captura = Some(captura);
                self.atual = Some((fonte.id, fonte.nome.clone()));
            }
            Err(e) => self.erro = Some(format!("Não deu para capturar \"{}\": {e}.", fonte.nome)),
        }
    }

    fn parar(&mut self) {
        self.captura = None;
        self.atual = None;
        self.previa = None;
        self.resolucao = (0, 0);
        self.erro = None;
        self.medidor = Medidor::default();
    }

    /// Busca o quadro novo (se houver) e atualiza a textura da prévia.
    fn receber_quadro(&mut self, ctx: &egui::Context) {
        let Some(captura) = &self.captura else {
            return;
        };
        if let Some(erro) = captura.erro() {
            let nome = self
                .atual
                .as_ref()
                .map(|(_, n)| n.clone())
                .unwrap_or_default();
            self.parar();
            self.erro = Some(match erro {
                ErroCaptura::FonteIndisponivel => {
                    format!("\"{nome}\" foi fechada ou desconectada. Escolha outra fonte.")
                }
                outro => format!("A captura parou: {outro}."),
            });
            self.atualizar_lista();
            return;
        }
        let Some(quadro) = captura.ultimo_quadro() else {
            return;
        };
        self.medidor.contar();
        self.resolucao = (quadro.largura_original, quadro.altura_original);
        let imagem = egui::ColorImage::from_rgba_unmultiplied(
            [quadro.largura as usize, quadro.altura as usize],
            &quadro.rgba,
        );
        match &mut self.previa {
            Some(textura) => textura.set(imagem, egui::TextureOptions::LINEAR),
            None => {
                self.previa =
                    Some(ctx.load_texture("previa", imagem, egui::TextureOptions::LINEAR));
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) -> Acao {
        let ctx = ui.ctx().clone();
        self.receber_quadro(&ctx);
        let mut acao = Acao::Nenhuma;

        egui::Panel::left("fontes")
            .default_size(280.0)
            .resizable(true)
            .show(ui, |ui| {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("← Voltar").clicked() {
                        acao = Acao::Voltar;
                    }
                    if ui.button("Atualizar lista").clicked() {
                        self.atualizar_lista();
                    }
                });
                ui.add_space(8.0);
                egui::ScrollArea::vertical().show(ui, |ui| {
                    self.lista_de_fontes(ui, &ctx);
                });
            });

        egui::CentralPanel::default().show(ui, |ui| self.area_da_previa(ui));
        acao
    }

    fn lista_de_fontes(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let fontes = match &self.fontes {
            Ok(fontes) => fontes.clone(),
            Err(ErroCaptura::NaoSuportado) => {
                ui.label("A captura de tela ainda não funciona neste sistema.");
                ui.weak("Por enquanto só no Windows; Linux e macOS vêm numa fase seguinte.");
                return;
            }
            Err(e) => {
                ui.colored_label(ui.visuals().error_fg_color, format!("Erro ao listar: {e}"));
                return;
            }
        };

        let atual = self.atual.as_ref().map(|(id, _)| *id);
        let mut escolhida = None;
        for (titulo, monitores) in [("Monitores", true), ("Janelas", false)] {
            ui.strong(titulo);
            let do_grupo: Vec<&Fonte> = fontes
                .iter()
                .filter(|f| matches!(f.id, FonteId::Monitor(_)) == monitores)
                .collect();
            if do_grupo.is_empty() {
                ui.weak("Nenhum encontrado.");
            }
            for fonte in do_grupo {
                let selecionada = atual == Some(fonte.id);
                let resposta = ui
                    .add(
                        egui::Button::selectable(selecionada, &fonte.nome)
                            .truncate()
                            .min_size(egui::vec2(ui.available_width(), 0.0)),
                    )
                    .on_hover_text(&fonte.nome);
                if resposta.clicked() {
                    escolhida = Some(fonte.clone());
                }
                if !fonte.detalhe.is_empty() {
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        ui.add(
                            egui::Label::new(egui::RichText::new(&fonte.detalhe).small().weak())
                                .truncate(),
                        );
                    });
                }
                ui.add_space(2.0);
            }
            ui.add_space(12.0);
        }
        if let Some(fonte) = escolhida
            && atual != Some(fonte.id)
        {
            self.iniciar(ctx, &fonte);
        }
    }

    fn area_da_previa(&mut self, ui: &mut egui::Ui) {
        if let Some(erro) = &self.erro {
            ui.colored_label(ui.visuals().warn_fg_color, erro);
            ui.add_space(6.0);
        }

        let Some((_, nome)) = self.atual.clone() else {
            ui.centered_and_justified(|ui| {
                ui.weak("Escolha um monitor ou uma janela na lista para ver a prévia.");
            });
            return;
        };

        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Parar").clicked() {
                    self.parar();
                }
                if self.resolucao.0 > 0 {
                    ui.weak(format!(
                        "{} × {} · {:.0} quadros/s na prévia",
                        self.resolucao.0,
                        self.resolucao.1,
                        self.medidor.por_segundo()
                    ));
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(&nome).strong()).truncate());
                });
            });
        });
        ui.weak("Só você vê esta prévia. O envio para os amigos chega nas próximas fases.");
        ui.add_space(6.0);

        match &self.previa {
            Some(textura) => {
                let espaco = ui.available_size();
                let tamanho = textura.resolution_vec2();
                let escala = (espaco.x / tamanho.x).min(espaco.y / tamanho.y);
                let tamanho = tamanho * escala;
                ui.vertical_centered(|ui| {
                    ui.image(egui::load::SizedTexture::new(textura.id(), tamanho));
                });
            }
            None => {
                ui.centered_and_justified(|ui| {
                    ui.weak("Esperando o primeiro quadro… (janelas minimizadas não enviam imagem)");
                });
            }
        }
    }
}

/// Conta os quadros mostrados no último segundo.
#[derive(Default)]
struct Medidor {
    marcas: Vec<Instant>,
}

impl Medidor {
    fn contar(&mut self) {
        let agora = Instant::now();
        self.marcas.push(agora);
        self.marcas
            .retain(|t| agora.duration_since(*t) <= Duration::from_secs(1));
    }

    fn por_segundo(&self) -> f32 {
        // Se a imagem parou (tela sem mudanças), a conta cai para zero.
        self.marcas
            .iter()
            .filter(|t| t.elapsed() <= Duration::from_secs(1))
            .count() as f32
    }
}
