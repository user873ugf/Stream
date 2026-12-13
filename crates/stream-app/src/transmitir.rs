//! Tela "Transmitir": escolher o monitor ou a janela, ver a prévia ao vivo, conferir o vídeo
//! codificado pela placa de vídeo, escolher o som (um aplicativo só ou o PC inteiro) e abrir a
//! transmissão para os amigos assistirem.
//!
//! A transmissão (convite, sala de espera e quem está assistindo) continua aberta ao trocar de
//! fonte ou de resolução: o encoder novo passa a mandar os quadros para as mesmas pessoas.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use stream_audio::{AppComSom, CapturaDeSom, FonteDeSom, PacoteDeAudio};
use stream_capture::{Borda, Captura, ErroCaptura, Fonte, FonteId, Opcoes};
use stream_encode::{CodecDeVideo, Config, GravadorMp4, Grupo, Resolucao};
use stream_net::{Emissor, Espectador, Quadro, SituacaoEncontro, Som, Transmissao};

use crate::perfil::{Perfil, Reconhecimento, texto_do_reconhecimento};

/// Duração do clipe de teste.
const SEGUNDOS_DE_TESTE: f64 = 10.0;

/// De onde vem o som, como escolhido na tela.
#[derive(Debug, Clone, PartialEq, Eq)]
enum EscolhaDeSom {
    /// Janela: só o aplicativo dela (se o Windows permitir). Monitor: o PC inteiro.
    Automatico,
    PcInteiro,
    Aplicativo {
        pid: u32,
        nome: String,
    },
    Nenhum,
}

/// O que a tela pede para o app fazer depois de desenhar.
pub enum Acao {
    Nenhuma,
    Voltar,
}

pub struct Transmitir {
    perfil: Rc<RefCell<Perfil>>,
    fontes: Result<Vec<Fonte>, ErroCaptura>,
    /// Fonte em captura (guardada porque a lista pode mudar).
    atual: Option<Fonte>,
    captura: Option<Captura>,
    /// Resolução máxima do vídeo codificado.
    resolucao_envio: Resolucao,
    /// Encoders da captura atual (um por codec que alguém está usando).
    grupo: Option<Grupo>,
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
    /// Transmissão aberta para os amigos.
    transmissao: Option<Transmissao>,
    /// Para onde o encoder manda os quadros (a transmissão aberta, se houver).
    emissor: Arc<Mutex<Option<Emissor>>>,
    erro_transmissao: Option<String>,
    /// Taxa de envio de cada pessoa.
    medidas_espectadores: Vec<(u64, MedidaDeTaxa)>,
    escolha_som: EscolhaDeSom,
    /// Aplicativos com som, para a lista de escolha.
    apps_com_som: Vec<AppComSom>,
    captura_som: Option<CapturaDeSom>,
    /// Fonte que a captura de som atual tentou abrir (mesmo que tenha dado erro).
    som_aberto: Option<FonteDeSom>,
    erro_som: Option<String>,
    /// Ganho do som enviado (1 a 5 = 100 % a 500 %), guardado no perfil.
    ganho_som: f32,
}

impl Transmitir {
    pub fn new(perfil: Rc<RefCell<Perfil>>) -> Self {
        let ganho_som = f32::from(perfil.borrow().configuracoes.ganho_do_som) / 100.0;
        Self {
            ganho_som: ganho_som.clamp(1.0, stream_audio::GANHO_MAXIMO),
            perfil,
            fontes: stream_capture::listar_fontes(),
            atual: None,
            captura: None,
            resolucao_envio: Resolucao::P1080,
            grupo: None,
            medida: MedidaDoEncoder::default(),
            gravador: Arc::new(Mutex::new(None)),
            erro_gravacao: Arc::new(Mutex::new(None)),
            gravando: None,
            clipe: None,
            previa: None,
            resolucao: (0, 0),
            erro: None,
            medidor: Medidor::default(),
            transmissao: None,
            emissor: Arc::new(Mutex::new(None)),
            erro_transmissao: None,
            medidas_espectadores: Vec::new(),
            escolha_som: EscolhaDeSom::Automatico,
            apps_com_som: stream_audio::listar_aplicativos().unwrap_or_default(),
            captura_som: None,
            som_aberto: None,
            erro_som: None,
        }
    }

    fn atualizar_lista(&mut self) {
        self.fontes = stream_capture::listar_fontes();
        self.apps_com_som = stream_audio::listar_aplicativos().unwrap_or_default();
    }

    fn iniciar(&mut self, ctx: &egui::Context, fonte: &Fonte) {
        // Para a captura anterior antes de abrir outra (a transmissão continua aberta).
        self.parar_captura();
        let ctx = ctx.clone();
        let ao_chegar = Arc::new(move || ctx.request_repaint());

        // Cada pacote do encoder vai para quem está assistindo e para o gravador, se houver um
        // clipe sendo gravado.
        let gravador = Arc::clone(&self.gravador);
        let erro_gravacao = Arc::clone(&self.erro_gravacao);
        let emissor = Arc::clone(&self.emissor);
        let destino: stream_encode::DestinoCompartilhado = Arc::new(move |pacote| {
            if let Some(emissor) = travar(&emissor).as_ref()
                && emissor.tem_espectadores()
            {
                emissor.enviar(&Quadro {
                    codec: pacote.codec,
                    dados: pacote.dados.as_slice().into(),
                    tempo_100ns: pacote.tempo_100ns,
                    chave: pacote.chave,
                });
            }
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
        let grupo = Grupo::default();
        grupo.definir_codecs(&self.codecs_necessarios());
        let codificador = stream_encode::codificadores(config, grupo.clone(), destino);

        let opcoes = Opcoes {
            mostrar_borda: self.perfil.borrow().configuracoes.mostrar_borda,
            ..Opcoes::default()
        };
        match Captura::iniciar(fonte.id, opcoes, ao_chegar, Some(codificador)) {
            Ok(captura) => {
                self.captura = Some(captura);
                self.grupo = Some(grupo);
                self.atual = Some(fonte.clone());
            }
            Err(e) => self.erro = Some(format!("Não deu para capturar \"{}\": {e}.", fonte.nome)),
        }
    }

    /// Codecs que precisam de encoder agora: os das pessoas assistindo e o H.264, que fica
    /// sempre ligado quando ninguém assiste (mostra a placa funcionando) e enquanto grava o
    /// clipe de teste (o .mp4 é H.264).
    fn codecs_necessarios(&self) -> Vec<CodecDeVideo> {
        let mut codecs = self
            .transmissao
            .as_ref()
            .map(Transmissao::codecs_em_uso)
            .unwrap_or_default();
        if codecs.is_empty() || self.gravando.is_some() {
            codecs.push(CodecDeVideo::H264);
        }
        codecs
    }

    /// Para tudo: a captura e a transmissão.
    fn parar(&mut self) {
        self.parar_captura();
        self.encerrar_transmissao();
    }

    fn parar_captura(&mut self) {
        self.terminar_clipe();
        self.captura_som = None;
        self.som_aberto = None;
        self.erro_som = None;
        self.captura = None;
        self.grupo = None;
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
            self.parar_captura();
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
        self.atualizar_som();
        // Um encoder para cada codec que alguém está usando (e o H.264 para o clipe de teste).
        if let Some(grupo) = &self.grupo {
            grupo.definir_codecs(&self.codecs_necessarios());
        }
        // Alguém entrou ou perdeu pacotes: o próximo quadro sai como quadro-chave.
        if let (Some(transmissao), Some(grupo)) = (&self.transmissao, &self.grupo)
            && transmissao.quadro_chave_pedido()
        {
            grupo.pedir_quadro_chave();
        }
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
                ui.label("A captura de tela não funciona neste sistema.");
                ui.weak(if cfg!(target_os = "linux") {
                    "No Linux ela precisa de uma sessão gráfica (X11 ou Wayland) e do GStreamer."
                } else if cfg!(target_os = "macos") {
                    "No Mac ela precisa do macOS 12.3 ou mais novo."
                } else {
                    "O Stream captura a tela no Windows, no Linux e no macOS."
                });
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
        let motivo_da_borda = match self.captura.as_ref().map(Captura::borda) {
            Some(Borda::SemSuporte) => Some(
                "A borda amarela continua: este Windows não deixa desligá-la (só o Windows 11 \
                 deixa).",
            ),
            Some(Borda::Negada) => {
                Some("A borda amarela continua: o Windows não deu permissão para desligá-la.")
            }
            _ => None,
        };
        if let Some(motivo) = motivo_da_borda {
            ui.weak(motivo);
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
        ui.add_space(4.0);
        self.area_do_envio(ui, &fonte);
        self.area_do_som(ui);
        ui.add_space(4.0);
        ui.separator();
        self.area_da_transmissao(ui);
        ui.separator();
        ui.add_space(4.0);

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
        let Some(grupo) = &self.grupo else {
            return;
        };
        // O encoder do melhor codec em uso aparece na linha; os outros, no texto de ajuda.
        let paineis: Vec<_> = grupo
            .paineis()
            .into_iter()
            .map(|(_, p)| p.estado())
            .collect();
        let Some(estado) = paineis.first().cloned() else {
            return;
        };
        let outros: Vec<String> = paineis
            .iter()
            .skip(1)
            .map(|e| match (&e.erro, &e.encoder) {
                (Some(erro), _) => format!("{}: {erro}", nome_do_codec(e.codec)),
                (None, Some(encoder)) => encoder.clone(),
                (None, None) => format!("{}: abrindo…", nome_do_codec(e.codec)),
            })
            .collect();
        self.medida.atualizar(estado.quadros, estado.bytes);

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
                    format!(
                        "Codificação {} na placa de vídeo indisponível: {erro}.",
                        nome_do_codec(estado.codec)
                    ),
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
                     Quadros pulados por estarem chegando rápido demais: {}.{}",
                    megabits(f64::from(estado.bitrate_alvo)),
                    estado.descartados,
                    if outros.is_empty() {
                        String::new()
                    } else {
                        format!(
                            "\nOutros encoders ligados (cada pessoa recebe o melhor codec que \
                             o PC dela decodifica): {}.",
                            outros.join("; ")
                        )
                    }
                ));
            } else {
                ui.weak("Abrindo o encoder da placa de vídeo…");
            }
        });
        // Fonte menor que a resolução escolhida: o vídeo não é aumentado.
        let (largura, altura) = self.resolucao;
        let (caixa_l, caixa_a) = self.resolucao_envio.caixa();
        if self.resolucao_envio != Resolucao::Original
            && largura > 0
            && largura < caixa_l
            && altura < caixa_a
        {
            ui.weak(format!(
                "Sua tela tem {largura} × {altura}; o vídeo sai nesse tamanho (não dá para aumentar \
                 além da tela)."
            ));
        }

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

impl Transmitir {
    /// Aplicativo da janela em captura, se for uma janela.
    fn app_da_janela(&self) -> Option<(u32, String)> {
        match self.atual.as_ref()?.id {
            FonteId::Janela(janela) => stream_audio::processo_da_janela(janela),
            FonteId::Monitor(_) => None,
        }
    }

    /// De onde o som deve vir agora (`None`: sem som ou sem captura).
    fn fonte_de_som(&self) -> Option<FonteDeSom> {
        self.atual.as_ref()?;
        match &self.escolha_som {
            EscolhaDeSom::Nenhum => None,
            EscolhaDeSom::PcInteiro => Some(FonteDeSom::PcInteiro),
            EscolhaDeSom::Aplicativo { pid, .. } => Some(FonteDeSom::Aplicativo { pid: *pid }),
            EscolhaDeSom::Automatico => Some(match self.app_da_janela() {
                Some((pid, _)) if stream_audio::suporta_som_de_aplicativo() => {
                    FonteDeSom::Aplicativo { pid }
                }
                _ => FonteDeSom::PcInteiro,
            }),
        }
    }

    /// Abre, troca ou fecha a captura de som conforme a escolha e a fonte de vídeo.
    fn atualizar_som(&mut self) {
        let desejada = if stream_audio::suportado() {
            self.fonte_de_som()
        } else {
            None
        };
        if desejada == self.som_aberto {
            return;
        }
        self.captura_som = None;
        self.erro_som = None;
        self.som_aberto = desejada;
        let Some(fonte) = desejada else {
            return;
        };
        // Cada pacote de som vai para quem está assistindo, pela mesma conexão do vídeo.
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
                // O ganho escolhido continua valendo ao trocar de fonte.
                captura.definir_ganho(self.ganho_som);
                self.captura_som = Some(captura);
            }
            Err(e) => self.erro_som = Some(e.to_string()),
        }
    }

    fn texto_da_escolha(&self, escolha: &EscolhaDeSom) -> String {
        match escolha {
            EscolhaDeSom::Automatico => match self.app_da_janela() {
                Some((_, nome)) if stream_audio::suporta_som_de_aplicativo() => {
                    format!("Automático: só {nome}")
                }
                _ => "Automático: PC inteiro".into(),
            },
            EscolhaDeSom::PcInteiro => "PC inteiro".into(),
            EscolhaDeSom::Aplicativo { nome, .. } => format!("Só {nome}"),
            EscolhaDeSom::Nenhum => "Sem som".into(),
        }
    }

    /// Linha "Som:": de onde vem o som e se ele está chegando.
    fn area_do_som(&mut self, ui: &mut egui::Ui) {
        if !stream_audio::suportado() {
            ui.horizontal(|ui| {
                ui.label("Som:");
                ui.weak(format!("{}.", stream_audio::MENSAGEM_SEM_SOM));
            });
            return;
        }
        let mut nova = self.escolha_som.clone();
        let mut abriu = false;
        ui.horizontal(|ui| {
            ui.label("Som:");
            let resposta = egui::ComboBox::from_id_salt("escolha_som")
                .selected_text(self.texto_da_escolha(&self.escolha_som))
                .width(220.0)
                .show_ui(ui, |ui| {
                    for escolha in [
                        EscolhaDeSom::Automatico,
                        EscolhaDeSom::PcInteiro,
                        EscolhaDeSom::Nenhum,
                    ] {
                        let texto = self.texto_da_escolha(&escolha);
                        ui.selectable_value(&mut nova, escolha, texto);
                    }
                    if stream_audio::suporta_som_de_aplicativo() {
                        ui.separator();
                        if self.apps_com_som.is_empty() {
                            ui.weak("Nenhum aplicativo com som aberto.");
                        }
                        for app in &self.apps_com_som {
                            let escolha = EscolhaDeSom::Aplicativo {
                                pid: app.pid,
                                nome: app.nome.clone(),
                            };
                            let texto = if app.tocando {
                                format!("Só {} 🔊", app.nome)
                            } else {
                                format!("Só {}", app.nome)
                            };
                            ui.selectable_value(&mut nova, escolha, texto);
                        }
                    } else {
                        ui.weak(format!(
                            "Som de um aplicativo só: {}.",
                            stream_audio::REQUISITO_DO_SOM_DE_APLICATIVO
                        ));
                    }
                });
            abriu = resposta.response.clicked();
            ui.label("Ganho:");
            let ganho = ui
                .add(
                    egui::Slider::new(&mut self.ganho_som, 1.0..=stream_audio::GANHO_MAXIMO)
                        .custom_formatter(|v, _| format!("{:.0} %", v * 100.0))
                        .custom_parser(|t| {
                            t.trim()
                                .trim_end_matches('%')
                                .trim()
                                .parse::<f64>()
                                .ok()
                                .map(|v| v / 100.0)
                        }),
                )
                .on_hover_text(
                    "Aumenta o som enviado sem mudar o volume do seu PC. Um limitador evita \
                     estourar.",
                );
            if ganho.changed()
                && let Some(captura) = &self.captura_som
            {
                captura.definir_ganho(self.ganho_som);
            }
            // Lembra o ganho ao soltar o controle (não a cada passo do arraste).
            if ganho.drag_stopped() || (ganho.changed() && !ganho.dragged()) {
                let mut perfil = self.perfil.borrow_mut();
                perfil.configuracoes.ganho_do_som = (self.ganho_som * 100.0).round() as u16;
                perfil.salvar_configuracoes();
            }
            match (&self.captura_som, &self.erro_som) {
                (_, Some(erro)) => {
                    ui.colored_label(ui.visuals().warn_fg_color, primeira_maiuscula(erro));
                }
                (Some(captura), None) => {
                    let estado = captura.estado();
                    if let Some(erro) = &estado.erro {
                        ui.colored_label(ui.visuals().warn_fg_color, primeira_maiuscula(erro));
                    } else {
                        ui.add(
                            egui::ProgressBar::new(estado.nivel)
                                .desired_width(80.0)
                                .desired_height(8.0),
                        )
                        .on_hover_text("Volume do som capturado agora.");
                        ui.weak(if estado.descricao.is_empty() {
                            "abrindo…".to_string()
                        } else {
                            format!("capturando: {}", estado.descricao)
                        });
                    }
                }
                (None, None) => {
                    ui.weak("quem assiste só vê a imagem.");
                }
            }
        });
        // Abriu a lista: atualiza quem está tocando som.
        if abriu {
            self.apps_com_som = stream_audio::listar_aplicativos().unwrap_or_default();
        }
        self.escolha_som = nova;
    }

    fn abrir_transmissao(&mut self) {
        let mut conexao = self.perfil.borrow().conexao();
        conexao.codecs = stream_encode::codecs_suportados();
        match Transmissao::iniciar(conexao) {
            Ok(t) => {
                *travar(&self.emissor) = Some(t.emissor());
                self.transmissao = Some(t);
                self.erro_transmissao = None;
            }
            Err(e) => {
                self.erro_transmissao = Some(format!("Não deu para abrir a transmissão: {e}."));
            }
        }
    }

    fn encerrar_transmissao(&mut self) {
        *travar(&self.emissor) = None;
        self.transmissao = None;
        self.medidas_espectadores.clear();
    }

    /// Linha "Amigos": abrir a transmissão, o convite, a sala de espera e quem está assistindo.
    fn area_da_transmissao(&mut self, ui: &mut egui::Ui) {
        if let Some(erro) = &self.erro_transmissao {
            ui.colored_label(ui.visuals().warn_fg_color, erro);
        }
        let Some(transmissao) = &self.transmissao else {
            ui.horizontal(|ui| {
                ui.label("Amigos:");
                if ui
                    .button("Abrir transmissão")
                    .on_hover_text(
                        "Cria um convite para até 3 pessoas. Você aprova cada uma antes de ela \
                         ver a sua tela; a conexão é direta e cifrada.",
                    )
                    .clicked()
                {
                    self.abrir_transmissao();
                }
                ui.weak("Só você vê esta prévia até abrir a transmissão.");
            });
            return;
        };

        let mut encerrar = false;
        let convite = transmissao.convite();
        ui.horizontal_wrapped(|ui| {
            ui.label("Convite:");
            ui.strong(egui::RichText::new(&convite).monospace().size(16.0));
            if ui
                .small_button("Copiar")
                .on_hover_text("Mande para quem vai assistir (ele não mostra o seu IP).")
                .clicked()
            {
                ui.ctx().copy_text(convite.clone());
            }
            ui.weak(format!(
                "· {}",
                texto_da_situacao(
                    &transmissao.situacao_do_encontro(),
                    &self.perfil.borrow().configuracoes.descricao_do_modo()
                )
            ));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Encerrar transmissão").clicked() {
                    encerrar = true;
                }
            });
        });

        // Sala de espera: quem pediu para entrar.
        let pedidos = transmissao.pedidos();
        let tem_lugar = transmissao.tem_lugar();
        for pedido in &pedidos {
            let reconhecimento = self.perfil.borrow().reconhecer(&pedido.pessoa);
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("• {} quer assistir", pedido.pessoa.nome));
                ui.monospace(&pedido.pessoa.resumo).on_hover_text(
                    "Identidade de quem pediu. Se quiser ter certeza, peça para a pessoa ler a \
                     identidade dela (em Configurações) e compare.",
                );
                let texto = texto_do_reconhecimento(&reconhecimento, &pedido.pessoa.nome);
                if reconhecimento == Reconhecimento::NomeDeOutro {
                    ui.colored_label(ui.visuals().warn_fg_color, texto);
                } else {
                    ui.weak(texto);
                }
                if ui
                    .add_enabled(tem_lugar, egui::Button::new("Aceitar"))
                    .on_disabled_hover_text(format!(
                        "Já há {} pessoas assistindo.",
                        stream_net::MAX_ESPECTADORES
                    ))
                    .clicked()
                {
                    transmissao.aceitar(pedido.id);
                    self.perfil.borrow_mut().lembrar(&pedido.pessoa);
                }
                if ui.button("Recusar").clicked() {
                    transmissao.recusar(pedido.id);
                }
            });
        }

        let espectadores = transmissao.espectadores();
        self.medidas_espectadores
            .retain(|(id, _)| espectadores.iter().any(|e| e.id == *id));
        if espectadores.is_empty() && pedidos.is_empty() {
            ui.weak(format!(
                "Ninguém assistindo ainda (até {}). Em quem vai assistir: Assistir → cole o \
                 convite → você aprova aqui.",
                stream_net::MAX_ESPECTADORES
            ));
        }
        let mut remover = None;
        for espectador in &espectadores {
            let taxa = match self
                .medidas_espectadores
                .iter_mut()
                .find(|(id, _)| *id == espectador.id)
            {
                Some((_, medida)) => medida,
                None => {
                    self.medidas_espectadores
                        .push((espectador.id, MedidaDeTaxa::default()));
                    &mut self
                        .medidas_espectadores
                        .last_mut()
                        .expect("acabou de entrar")
                        .1
                }
            };
            taxa.atualizar(espectador.quadros, espectador.bytes);
            ui.horizontal(|ui| {
                ui.label(texto_do_espectador(espectador, taxa))
                    .on_hover_text(
                        "O código de segurança tem que ser igual ao que aparece para quem \
                         assiste. Se for diferente, alguém pode estar no meio da conexão.",
                    );
                if ui.small_button("Remover").clicked() {
                    remover = Some(espectador.id);
                }
            });
        }
        if let Some(id) = remover {
            transmissao.remover(id);
        }
        if encerrar {
            self.encerrar_transmissao();
        }
    }
}

/// "conectado (descentralizado, 3 de 4 relays)", "servidor fora do ar: ..."
pub fn texto_da_situacao(situacao: &SituacaoEncontro, modo: &str) -> String {
    if situacao.conectados > 0 {
        if situacao.total > 1 {
            format!(
                "{modo}: {} de {} relays conectados",
                situacao.conectados, situacao.total
            )
        } else {
            format!("{modo}: conectado")
        }
    } else if let Some(erro) = &situacao.erro {
        format!("{modo}: sem conexão ({erro})")
    } else {
        format!("{modo}: conectando…")
    }
}

fn nome_do_codec(codec: Option<CodecDeVideo>) -> &'static str {
    codec.map_or("de vídeo", CodecDeVideo::nome)
}

fn texto_do_espectador(espectador: &Espectador, taxa: &MedidaDeTaxa) -> String {
    let quem = format!(
        "• {} ({})",
        espectador.pessoa.nome, espectador.pessoa.resumo
    );
    if !espectador.conectado {
        return format!("{quem} · abrindo a conexão direta…");
    }
    let codigo = espectador
        .codigo_seguranca
        .as_deref()
        .map(|c| format!(" · código de segurança {c}"))
        .unwrap_or_default();
    let codec = espectador
        .codec
        .map(|c| format!(" · {}", c.nome()))
        .unwrap_or_default();
    format!(
        "{quem} · assistindo, conexão direta e cifrada{codigo}{codec} · {:.0} quadros/s · {}",
        taxa.quadros_por_segundo,
        megabits(taxa.bits_por_segundo)
    )
}

/// Quadros e bits por segundo a partir de totais, medidos a cada segundo.
#[derive(Default)]
pub struct MedidaDeTaxa {
    ultima: Option<(Instant, u64, u64)>,
    pub quadros_por_segundo: f64,
    pub bits_por_segundo: f64,
}

impl MedidaDeTaxa {
    pub fn atualizar(&mut self, quadros: u64, bytes: u64) {
        let agora = Instant::now();
        match self.ultima {
            None => self.ultima = Some((agora, quadros, bytes)),
            Some((antes, q, b)) => {
                let passou = agora.duration_since(antes).as_secs_f64();
                if passou >= 1.0 {
                    self.quadros_por_segundo = quadros.saturating_sub(q) as f64 / passou;
                    self.bits_por_segundo = bytes.saturating_sub(b) as f64 * 8.0 / passou;
                    self.ultima = Some((agora, quadros, bytes));
                }
            }
        }
    }
}

fn travar<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// "8,7 Mb/s" ou "950 kb/s".
pub fn megabits(bits_por_segundo: f64) -> String {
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

/// Abre a pasta do arquivo (no Windows e no Mac, com o arquivo selecionado).
fn abrir_pasta_com(caminho: &std::path::Path) {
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

/// "a janela fechou" → "A janela fechou."
fn primeira_maiuscula(texto: &str) -> String {
    let mut letras = texto.chars();
    match letras.next() {
        Some(p) => p.to_uppercase().chain(letras).collect::<String>() + ".",
        None => String::new(),
    }
}

/// Quadros e bits por segundo que saem do encoder.
type MedidaDoEncoder = MedidaDeTaxa;

/// Conta os quadros mostrados no último segundo.
#[derive(Default)]
pub struct Medidor {
    marcas: Vec<Instant>,
}

impl Medidor {
    pub fn contar(&mut self) {
        let agora = Instant::now();
        self.marcas.push(agora);
        self.marcas
            .retain(|t| agora.duration_since(*t) <= Duration::from_secs(1));
    }

    pub fn por_segundo(&self) -> f32 {
        // Se a imagem parou (tela sem mudanças), a conta cai para zero.
        self.marcas
            .iter()
            .filter(|t| t.elapsed() <= Duration::from_secs(1))
            .count() as f32
    }
}
