//! Tela "Transmitir": escolher o monitor ou a janela, ver a prévia ao vivo e conferir o
//! vídeo codificado pela placa de vídeo (com um clipe de teste em .mp4).
//!
//! Nesta fase a imagem só fica no próprio PC; o envio para os amigos chega nas próximas fases.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use stream_capture::{Captura, ErroCaptura, Fonte, FonteId, Opcoes};
use stream_encode::{Config, GravadorMp4, Painel, Resolucao};

/// Duração do clipe de teste.
const SEGUNDOS_DE_TESTE: f64 = 10.0;

/// O que a tela pede para o app fazer depois de desenhar.
pub enum Acao {
    Nenhuma,
    Voltar,
}

pub struct Transmitir {
    fontes: Result<Vec<Fonte>, ErroCaptura>,
    /// Fonte em captura (guardada porque a lista pode mudar).
    atual: Option<Fonte>,
    captura: Option<Captura>,
    /// Resolução máxima do vídeo codificado.
    resolucao_envio: Resolucao,
    /// Estado do encoder da captura atual.
    painel: Option<Painel>,
    medida: MedidaDoEncoder,
    /// Gravador do clipe de teste, usado pela thread do encoder.
    gravador: Arc<Mutex<Option<GravadorMp4>>>,
    erro_gravacao: Arc<Mutex<Option<String>>>,
    /// Arquivo sendo gravado.
    gravando: Option<PathBuf>,
    /// Resultado do último clipe: o arquivo salvo ou o erro.
    clipe: Option<Result<PathBuf, String>>,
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
            resolucao_envio: Resolucao::P1080,
            painel: None,
            medida: MedidaDoEncoder::default(),
            gravador: Arc::new(Mutex::new(None)),
            erro_gravacao: Arc::new(Mutex::new(None)),
            gravando: None,
            clipe: None,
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

        // Cada pacote do encoder vai para o gravador, se houver um clipe sendo gravado.
        let gravador = Arc::clone(&self.gravador);
        let erro_gravacao = Arc::clone(&self.erro_gravacao);
        let destino = Box::new(move |pacote: &stream_encode::Pacote| {
            let mut gravador = travar(&gravador);
            if let Some(g) = gravador.as_mut()
                && let Err(e) = g.escrever(pacote)
            {
                *gravador = None;
                *travar(&erro_gravacao) = Some(e.to_string());
            }
        });
        let config = Config {
            resolucao: self.resolucao_envio,
            ..Config::default()
        };
        let (codificador, painel) = stream_encode::codificador(config, destino);

        match Captura::iniciar(fonte.id, Opcoes::default(), ao_chegar, Some(codificador)) {
            Ok(captura) => {
                self.captura = Some(captura);
                self.painel = Some(painel);
                self.atual = Some(fonte.clone());
            }
            Err(e) => self.erro = Some(format!("Não deu para capturar \"{}\": {e}.", fonte.nome)),
        }
    }

    fn parar(&mut self) {
        self.terminar_clipe();
        self.captura = None;
        self.painel = None;
        self.medida = MedidaDoEncoder::default();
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
                .map(|f| f.nome.clone())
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

        let atual = self.atual.as_ref().map(|f| f.id);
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

        let Some(fonte) = self.atual.clone() else {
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
                    ui.add(egui::Label::new(egui::RichText::new(&fonte.nome).strong()).truncate());
                });
            });
        });
        ui.weak("Só você vê esta prévia. O envio para os amigos chega nas próximas fases.");
        ui.add_space(4.0);
        self.area_do_envio(ui, &fonte);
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

impl Transmitir {
    /// Linha do encoder: resolução de envio, estado da placa e o clipe de teste.
    fn area_do_envio(&mut self, ui: &mut egui::Ui, fonte: &Fonte) {
        // Atualiza a tela a cada 0,1 s para os números e o tempo do clipe andarem.
        ui.ctx().request_repaint_after(Duration::from_millis(100));
        self.conferir_clipe();
        let Some(painel) = &self.painel else {
            return;
        };
        let estado = painel.estado();
        self.medida.atualizar(&estado);

        let mut nova_resolucao = self.resolucao_envio;
        ui.horizontal(|ui| {
            ui.label("Envio:");
            egui::ComboBox::from_id_salt("resolucao_envio")
                .selected_text(self.resolucao_envio.nome())
                .width(90.0)
                .show_ui(ui, |ui| {
                    for r in Resolucao::TODAS {
                        ui.selectable_value(&mut nova_resolucao, r, r.nome());
                    }
                });

            if let Some(erro) = &estado.erro {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    format!("Codificação na placa de vídeo indisponível: {erro}."),
                );
            } else if let Some(encoder) = &estado.encoder {
                ui.add(
                    egui::Label::new(format!(
                        "{encoder} · {} × {} · {:.0} quadros/s · {}",
                        estado.largura,
                        estado.altura,
                        self.medida.quadros_por_segundo,
                        megabits(self.medida.bits_por_segundo),
                    ))
                    .truncate(),
                )
                .on_hover_text(format!(
                    "Taxa pedida ao encoder: {}. Com a tela parada o encoder gasta menos.\n\
                     Quadros pulados por estarem chegando rápido demais: {}.",
                    megabits(f64::from(estado.bitrate_alvo)),
                    estado.descartados
                ));
            } else {
                ui.weak("Abrindo o encoder da placa de vídeo…");
            }
        });

        // O clipe de teste é só ferramenta de desenvolvimento: o app final não grava nada.
        // Some na versão de lançamento (`cargo build --release`).
        if cfg!(debug_assertions) {
            ui.horizontal(|ui| {
            let pronto = estado.erro.is_none() && estado.encoder.is_some();
            match &self.gravando {
                Some(_) => {
                    let segundos = travar(&self.gravador)
                        .as_ref()
                        .map_or(0.0, GravadorMp4::segundos);
                    ui.add_enabled(false, egui::Button::new("Gravando…"));
                    ui.weak(format!(
                        "{:.0} de {SEGUNDOS_DE_TESTE:.0} s (mexa em algo na tela para ver movimento no clipe)",
                        segundos.floor()
                    ));
                }
                None => {
                    if ui
                        .add_enabled(pronto, egui::Button::new("Gravar 10 s de teste"))
                        .on_hover_text("Salva o vídeo codificado pela placa num arquivo .mp4.")
                        .clicked()
                    {
                        self.comecar_clipe(&estado);
                    }
                    match &self.clipe {
                        Some(Ok(caminho)) => {
                            ui.weak(format!("Clipe salvo em {}", caminho.display()));
                            if ui.button("Abrir pasta").clicked() {
                                abrir_pasta_com(caminho);
                            }
                        }
                        Some(Err(e)) => {
                            ui.colored_label(ui.visuals().warn_fg_color, e);
                        }
                        None => {}
                    }
                }
            }
        });
        }

        if nova_resolucao != self.resolucao_envio {
            self.resolucao_envio = nova_resolucao;
            // O encoder abre com um tamanho fixo: troca de resolução recomeça a captura.
            let ctx = ui.ctx().clone();
            self.iniciar(&ctx, fonte);
        }
    }

    fn comecar_clipe(&mut self, estado: &stream_encode::Estado) {
        let caminho = match proximo_arquivo_de_teste() {
            Ok(c) => c,
            Err(e) => {
                self.clipe = Some(Err(format!("Não deu para criar a pasta do clipe: {e}.")));
                return;
            }
        };
        match GravadorMp4::novo(
            &caminho,
            estado.largura,
            estado.altura,
            estado.quadros_por_segundo,
        ) {
            Ok(g) => {
                *travar(&self.erro_gravacao) = None;
                *travar(&self.gravador) = Some(g);
                self.gravando = Some(caminho);
                self.clipe = None;
            }
            Err(e) => self.clipe = Some(Err(format!("Não deu para gravar: {e}."))),
        }
    }

    /// Termina o clipe quando chega a 10 s ou quando a gravação deu erro.
    fn conferir_clipe(&mut self) {
        if self.gravando.is_none() {
            return;
        }
        if let Some(e) = travar(&self.erro_gravacao).take() {
            self.gravando = None;
            self.clipe = Some(Err(format!("A gravação parou: {e}.")));
            return;
        }
        let segundos = travar(&self.gravador)
            .as_ref()
            .map_or(0.0, GravadorMp4::segundos);
        if segundos >= SEGUNDOS_DE_TESTE {
            self.terminar_clipe();
        }
    }

    fn terminar_clipe(&mut self) {
        let Some(caminho) = self.gravando.take() else {
            return;
        };
        let gravador = travar(&self.gravador).take();
        self.clipe = Some(match gravador.map(GravadorMp4::finalizar) {
            Some(Ok(())) => Ok(caminho),
            Some(Err(e)) => Err(format!("Não deu para salvar o clipe: {e}.")),
            None => Err("A gravação parou antes da hora.".into()),
        });
    }
}

fn travar<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// "8,7 Mb/s" ou "950 kb/s".
fn megabits(bits_por_segundo: f64) -> String {
    if bits_por_segundo >= 1_000_000.0 {
        format!("{:.1} Mb/s", bits_por_segundo / 1_000_000.0).replace('.', ",")
    } else {
        format!("{:.0} kb/s", bits_por_segundo / 1000.0)
    }
}

/// Próximo nome livre em Vídeos\Stream: "teste-1.mp4", "teste-2.mp4"...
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

/// Abre o Explorador de Arquivos com o arquivo selecionado.
fn abrir_pasta_com(caminho: &std::path::Path) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer")
        .arg(format!("/select,{}", caminho.display()))
        .spawn();
    #[cfg(not(windows))]
    let _ = caminho;
}

/// Quadros e bits por segundo que saem do encoder, medidos a cada segundo.
#[derive(Default)]
struct MedidaDoEncoder {
    ultima: Option<(Instant, u64, u64)>,
    quadros_por_segundo: f64,
    bits_por_segundo: f64,
}

impl MedidaDoEncoder {
    fn atualizar(&mut self, estado: &stream_encode::Estado) {
        let agora = Instant::now();
        match self.ultima {
            None => self.ultima = Some((agora, estado.quadros, estado.bytes)),
            Some((antes, quadros, bytes)) => {
                let passou = agora.duration_since(antes).as_secs_f64();
                if passou >= 1.0 {
                    self.quadros_por_segundo =
                        estado.quadros.saturating_sub(quadros) as f64 / passou;
                    self.bits_por_segundo =
                        estado.bytes.saturating_sub(bytes) as f64 * 8.0 / passou;
                    self.ultima = Some((agora, estado.quadros, estado.bytes));
                }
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
