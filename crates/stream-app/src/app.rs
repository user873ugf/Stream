//! O app: qual tela está aberta, a barra da janela, o tema em uso e o que continua funcionando
//! com a janela minimizada (transmissão, sons, ícone e overlays).

use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui::{self, Align, Layout, Rect, Ui, UiBuilder, Vec2, ViewportCommand, vec2};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use stream_capture::JanelaNaCaptura;
use stream_tema::botoes::Acao;
use stream_tema::{Alinhar, OndeIcone, Posicionar, Tela};

use crate::assistir::Assistir;
use crate::barra;
use crate::botoes::{self, Padrao};
use crate::configuracoes::{Configuracoes, Pedido};
use crate::cor_da_barra::CorDaBarra;
use crate::editor::{Editor, Saida};
use crate::icone_da_barra::{Estado, IconeDaBarra, Ordem, ha_onde_mostrar};
use crate::marca::Cor;
#[cfg(any(windows, target_os = "linux"))]
use crate::marca::{Miolo, marca};
use crate::overlays::Overlays;
use crate::perfil::{CorDoIcone, Perfil};
use crate::pip;
use crate::sons::{Aviso, Tocador};
use crate::temas::{self, Aberto};
use crate::textos::{T, definir_idioma, t};
use crate::transmissor::{Novidade, Transmissor};
use crate::transmitir::{Transmitir, ao_vivo_na_tela};
use crate::visual::componentes::{self as c, Botao, Cara};
use crate::visual::icones::Icone;
use crate::visual::{self, atual, caixa};

/// Tamanho dos botões da tela inicial com a janela no tamanho de referência.
const BOTAO_INICIAL: Vec2 = vec2(240.0, 44.0);
const REFERENCIA: Vec2 = vec2(820.0, 572.0);

/// O tema em uso, com o visual de cada tela já montado.
pub struct TemaEmUso {
    pub aberto: Aberto,
    visuais: [Rc<visual::Visual>; 4],
}

impl TemaEmUso {
    pub fn novo(aberto: Aberto) -> Self {
        let visuais = Tela::TODAS.map(|t| Rc::new(aberto.visual(t)));
        Self { aberto, visuais }
    }

    pub fn visual(&self, tela: Tela) -> Rc<visual::Visual> {
        Rc::clone(&self.visuais[tela as usize])
    }
}

/// No X11, o winit recebe os erros de todas as conexões do programa e fecha o app por eles. Os da
/// captura (a janela transmitida fechou, por exemplo) não são dele.
#[cfg(target_os = "linux")]
fn so_erros_da_janela(cc: &eframe::CreationContext<'_>) {
    use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
    let Ok(RawDisplayHandle::Xlib(x)) = cc.display_handle().map(|d| d.as_raw()) else {
        return;
    };
    let nossa = x.display.map_or(0, |d| d.as_ptr() as usize);
    winit::platform::x11::register_xlib_error_hook(Box::new(move |conexao, _| {
        conexao as usize != nossa
    }));
}

pub struct App {
    perfil: Rc<RefCell<Perfil>>,
    tema: TemaEmUso,
    /// Aberto com o tema padrão a pedido da pessoa: o tema dela fica guardado, sem uso.
    tema_de_socorro: bool,
    /// Último visual passado para o egui.
    aplicado: Option<Rc<visual::Visual>>,
    tela: Tela,
    motor: Transmissor,
    transmitir: Transmitir,
    assistir: Assistir,
    configuracoes: Configuracoes,
    editor: Option<Editor>,
    tocador: Tocador,
    overlays: Overlays,
    icone: Option<IconeDaBarra>,
    cor_da_barra: CorDaBarra,
    /// Cor do ícone que a janela já tem.
    icone_da_janela: Option<Cor>,
    /// Já tentou criar o ícone nesta transmissão.
    icone_tentado: bool,
    /// O sistema tem onde mostrar o ícone (conferido ao começar a transmissão).
    tem_onde_mostrar: bool,
    /// Pergunta ao fechar com a transmissão ativa.
    fechando: bool,
    escondida: bool,
    saindo: bool,
    /// Janela do app (no Windows, o `HWND`; no macOS, o `NSView`), para escondê-la da captura.
    janela: Option<isize>,
    wayland: bool,
    esconder_aplicado: Option<bool>,
}

impl App {
    pub fn novo(cc: &eframe::CreationContext<'_>, tema_padrao: bool) -> Self {
        let ctx = &cc.egui_ctx;
        let perfil = Rc::new(RefCell::new(Perfil::carregar()));
        definir_idioma(perfil.borrow().configuracoes.idioma);
        ctx.set_fonts(visual::definicoes(&temas::fontes()));
        let tema = if tema_padrao {
            Aberto::pronto(stream_tema::Pronto::Escuro)
        } else {
            temas::abrir(&perfil.borrow().configuracoes.tema)
                .unwrap_or_else(|| Aberto::pronto(stream_tema::Pronto::Escuro))
        };
        let (janela, wayland) = janela_nativa(cc);
        #[cfg(target_os = "linux")]
        so_erros_da_janela(cc);
        Self {
            tema: TemaEmUso::novo(tema),
            tema_de_socorro: tema_padrao,
            aplicado: None,
            tela: Tela::Start,
            motor: Transmissor::novo(ctx, Rc::clone(&perfil)),
            transmitir: Transmitir::nova(Rc::clone(&perfil)),
            assistir: Assistir::nova(Rc::clone(&perfil)),
            configuracoes: Configuracoes::nova(Rc::clone(&perfil)),
            editor: None,
            tocador: Tocador::default(),
            overlays: Overlays::novo(ctx, wayland),
            icone: None,
            cor_da_barra: CorDaBarra::nova(ctx),
            icone_da_janela: None,
            icone_tentado: false,
            tem_onde_mostrar: false,
            fechando: false,
            escondida: false,
            saindo: false,
            janela,
            wayland,
            esconder_aplicado: None,
            perfil,
        }
    }

    /// Aplica a opção "Esconder o Stream da captura de tela" quando ela muda (e ao abrir).
    fn esconder_da_captura(&mut self) {
        let esconder = self.perfil.borrow().configuracoes.esconder_da_captura;
        if self.esconder_aplicado == Some(esconder) {
            return;
        }
        self.esconder_aplicado = Some(esconder);
        self.configuracoes.janela_na_captura = Some(match self.janela {
            Some(janela) => {
                stream_capture::esconder_da_captura(janela, esconder).map_err(|e| e.to_string())
            }
            None => Ok(JanelaNaCaptura::Visivel),
        });
    }

    fn trocar_de_tema(&mut self, aberto: Aberto) {
        // O tema diz de que lado fica a lista; depois a pessoa muda como quiser.
        let lado = aberto.visual(Tela::Broadcast).e.lado_da_coluna;
        let mut perfil = self.perfil.borrow_mut();
        use crate::perfil::LugarDaLista as L;
        use stream_tema::Lado;
        let organizacao = &mut perfil.configuracoes.organizacao;
        let antes = self.tema.visual(Tela::Broadcast).e.lado_da_coluna;
        if lado != antes {
            organizacao.lista = match lado {
                Lado::Esquerda => L::Esquerda,
                Lado::Direita => L::Direita,
                Lado::Topo | Lado::Baixo => L::Topo,
            };
        }
        drop(perfil);
        self.tema = TemaEmUso::novo(aberto);
        self.tema_de_socorro = false;
    }

    fn cor_do_icone(&self) -> Cor {
        match self.perfil.borrow().configuracoes.cor_do_icone {
            CorDoIcone::Automatica => self.cor_da_barra.do_icone(),
            CorDoIcone::Branca => Cor::Branca,
            CorDoIcone::Preta => Cor::Preta,
        }
    }

    /// Põe na janela o ícone que a barra de tarefas mostra, na cor que aparece bem nela.
    fn cuidar_do_icone_da_janela(&mut self, ctx: &egui::Context) {
        let cor = self.cor_do_icone();
        if self.icone_da_janela == Some(cor) {
            return;
        }
        self.icone_da_janela = Some(cor);
        #[cfg(windows)]
        {
            let _ = ctx;
            if let Some(janela) = self.janela {
                stream_capture::definir_icone_da_janela(janela, |lado| {
                    marca(lado, cor, Miolo::Capsula)
                });
            }
        }
        // No Wayland o ícone vem do `stream.desktop`; no macOS, do pacote do app.
        #[cfg(target_os = "linux")]
        ctx.send_viewport_cmd(ViewportCommand::Icon(Some(std::sync::Arc::new(
            egui::IconData {
                rgba: marca(128, cor, Miolo::Capsula),
                width: 128,
                height: 128,
            },
        ))));
        #[cfg(not(any(windows, target_os = "linux")))]
        let _ = ctx;
    }

    fn cuidar_do_icone(&mut self, ctx: &egui::Context) {
        if !self.motor.ao_vivo() {
            self.icone = None;
            self.icone_tentado = false;
            if self.escondida {
                self.reaparecer(ctx);
            }
            return;
        }
        if !self.icone_tentado {
            self.icone_tentado = true;
            self.icone = IconeDaBarra::novo(ctx, self.cor_do_icone());
            self.tem_onde_mostrar = self.icone.is_some() && ha_onde_mostrar();
        }
        let ordens = self.icone.as_ref().map_or_else(Vec::new, |i| i.ordens());
        for ordem in ordens {
            match ordem {
                Ordem::Pausar => self.motor.definir_pausa(!self.motor.pausada),
                Ordem::Encerrar => self.motor.encerrar(),
                Ordem::Overlays => self.overlays.escondidos = !self.overlays.escondidos,
                Ordem::Abrir => {
                    self.tela = Tela::Broadcast;
                    self.editor = None;
                    self.reaparecer(ctx);
                }
            }
        }
        let estado = Estado {
            pausada: self.motor.pausada,
            pessoas: self.motor.nomes().len(),
            overlays: self
                .perfil
                .borrow()
                .configuracoes
                .overlays
                .ligados
                .then_some(!self.overlays.escondidos),
            cor: self.cor_do_icone(),
        };
        if let Some(icone) = &mut self.icone
            && self.motor.ao_vivo()
        {
            icone.mostrar(estado);
        }
    }

    fn reaparecer(&mut self, ctx: &egui::Context) {
        self.escondida = false;
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    /// Fechar a janela com a transmissão ativa deixa ela no ícone; sem ícone, pergunta.
    fn cuidar_do_fechar(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) || self.saindo || !self.motor.ao_vivo() {
            return;
        }
        ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        if self.pode_esconder() && self.perfil.borrow().configuracoes.avisou_do_icone {
            self.esconder(ctx);
        } else {
            self.fechando = true;
            self.reaparecer(ctx);
        }
    }

    /// No Wayland um programa não consegue esconder a própria janela.
    fn pode_esconder(&self) -> bool {
        self.tem_onde_mostrar && !self.wayland
    }

    fn esconder(&mut self, ctx: &egui::Context) {
        self.escondida = true;
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
    }

    fn pergunta_ao_fechar(&mut self, ctx: &egui::Context) {
        if !self.fechando {
            return;
        }
        let pode = self.pode_esconder();
        let (_, fora) = c::dialogo(ctx, "fechar", 440.0, |ui| {
            c::subtitulo(ui, t(T::AindaTransmitindo));
            c::apoio(
                ui,
                t(if pode {
                    T::ContinuaNoIcone
                } else {
                    T::SemIcone
                }),
            );
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if Botao::novo(t(T::ContinuarTransmitindo))
                    .cara(Cara::Primario)
                    .mostrar(ui)
                    .clicked()
                {
                    self.fechando = false;
                    if pode {
                        let mut perfil = self.perfil.borrow_mut();
                        perfil.configuracoes.avisou_do_icone = true;
                        perfil.salvar_configuracoes();
                        drop(perfil);
                        self.esconder(ctx);
                    } else {
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                    }
                }
                if Botao::novo(t(T::EncerrarEFechar))
                    .cara(Cara::Perigo)
                    .mostrar(ui)
                    .clicked()
                {
                    self.motor.encerrar();
                    self.saindo = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            });
        });
        if fora {
            self.fechando = false;
        }
    }

    fn contar_novidades(&mut self) {
        let novidades: Vec<Novidade> = self
            .motor
            .novidades
            .drain(..)
            .chain(self.assistir.novidades.drain(..))
            .collect();
        self.tocador
            .calar_enquanto(self.motor.som_inclui_o_stream());
        for n in novidades {
            let aviso = match &n {
                Novidade::Inicio => Aviso::Inicio,
                Novidade::Fim => Aviso::Fim,
                Novidade::Sala(a) => Aviso::do_acontecimento(a),
            };
            self.tocador
                .tocar(&self.perfil.borrow().configuracoes.sons, aviso);
            self.overlays.contar(&n);
        }
    }

    fn atalho_do_tema(&mut self, ctx: &egui::Context) {
        let atalho = egui::KeyboardShortcut::new(
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
            egui::Key::T,
        );
        if ctx.input_mut(|i| i.consume_shortcut(&atalho)) {
            let socorro = !self.tema_de_socorro;
            let aberto = if socorro {
                Some(Aberto::pronto(stream_tema::Pronto::Escuro))
            } else {
                temas::abrir(&self.perfil.borrow().configuracoes.tema)
            };
            self.tema = TemaEmUso::novo(aberto.unwrap_or_default());
            self.tema_de_socorro = socorro;
        }
    }

    /// Os três botões, no meio da janela, crescendo com ela.
    fn inicio(&mut self, ui: &mut Ui, area: Rect) {
        let acao = tela_inicial(ui, area);
        match acao {
            Some(Acao::AbrirTransmitir) => self.tela = Tela::Broadcast,
            Some(Acao::AbrirAssistir) => self.tela = Tela::Watch,
            Some(Acao::AbrirConfiguracoes) => self.tela = Tela::Settings,
            _ => {}
        }
        // O que a pessoa precisa saber logo ao abrir; some depois de lido.
        let aviso = {
            let perfil = self.perfil.borrow();
            perfil
                .aviso_da_chave
                .as_ref()
                .map(crate::perfil::aviso_da_chave)
        };
        if let Some(aviso) = aviso {
            let (_, fora) = c::dialogo(ui.ctx(), "chave", 460.0, |ui| {
                c::subtitulo(ui, t(T::SuaIdentidade));
                c::apoio(ui, &aviso);
                ui.add_space(8.0);
                if c::botao(ui, t(T::Entendi)).clicked() {
                    self.perfil.borrow_mut().aviso_da_chave = None;
                }
            });
            if fora {
                self.perfil.borrow_mut().aviso_da_chave = None;
            }
        }
    }

    /// Com a transmissão no ar e outra tela aberta, a barra lembra e deixa pausar e encerrar.
    fn meio_da_barra(motor: &mut Transmissor, tela: &mut Tela, ui: &mut Ui) {
        if !motor.ao_vivo() || *tela == Tela::Broadcast {
            return;
        }
        ao_vivo_na_tela(ui, motor.pausada);
        let pequeno = vec2(28.0, 28.0);
        let (icone, nome) = if motor.pausada {
            (Icone::Play, T::Retomar)
        } else {
            (Icone::Pausar, T::Pausar)
        };
        if Botao::icone(icone, t(nome))
            .cara(Cara::Leve)
            .minimo(pequeno)
            .mostrar(ui)
            .clicked()
        {
            motor.definir_pausa(!motor.pausada);
        }
        if Botao::icone(Icone::Parar, t(T::EncerrarStream))
            .cara(Cara::Leve)
            .minimo(pequeno)
            .mostrar(ui)
            .clicked()
        {
            motor.encerrar();
        }
        if Botao::icone(Icone::Antena, t(T::Transmitir))
            .cara(Cara::Leve)
            .minimo(pequeno)
            .mostrar(ui)
            .clicked()
        {
            *tela = Tela::Broadcast;
        }
    }

    fn configurar(&mut self, ui: &mut Ui) {
        let voltar =
            self.configuracoes
                .ui(ui, &mut self.motor, &mut self.tocador, &mut self.overlays);
        match self.configuracoes.pedido.take() {
            Some(Pedido::Tema(id)) => {
                if let Some(aberto) = temas::abrir(&id) {
                    self.perfil.borrow_mut().configuracoes.tema = id;
                    self.trocar_de_tema(aberto);
                    self.perfil.borrow_mut().salvar_configuracoes();
                }
            }
            Some(Pedido::Editor) => {
                let id = self.perfil.borrow().configuracoes.tema.clone();
                self.editor = Some(Editor::novo(self.tema.aberto.clone(), id));
            }
            None => {}
        }
        if voltar {
            self.tela = Tela::Start;
        }
    }

    fn editar(&mut self, ui: &mut Ui) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        match editor.ui(ui) {
            Saida::Nada => {}
            Saida::Fechar => self.editor = None,
            Saida::Aplicar(aberto, id) => {
                self.perfil.borrow_mut().configuracoes.tema = id;
                self.trocar_de_tema(aberto);
                self.perfil.borrow_mut().salvar_configuracoes();
            }
        }
    }
}

/// Os botões da tela inicial, com o tema em uso. Também serve à prévia do editor.
pub fn tela_inicial(ui: &mut Ui, area: Rect) -> Option<Acao> {
    let v = atual();
    // 80 % do tamanho de referência é o menor: abaixo disso não dá para ler nem acertar.
    let escala = (area.size() / REFERENCIA).min_elem().max(0.8) * v.escala;
    let mut padroes = vec![
        Padrao::novo(
            Acao::AbrirTransmitir,
            t(T::Transmitir),
            v.e.icon.transmitir.into(),
        ),
        Padrao::novo(
            Acao::AbrirAssistir,
            t(T::Assistir),
            v.e.icon.assistir.into(),
        ),
        Padrao::novo(
            Acao::AbrirConfiguracoes,
            t(T::Configuracoes),
            v.e.icon.configuracoes.into(),
        ),
    ];
    let lugar = |a: Acao| {
        let tela = match a {
            Acao::AbrirTransmitir => Tela::Broadcast,
            Acao::AbrirAssistir => Tela::Watch,
            _ => Tela::Settings,
        };
        v.e.home.ordem.iter().position(|t| *t == tela)
    };
    padroes.sort_by_key(|p| lugar(p.acao));
    let prontos = botoes::arrumar(&padroes, None);
    let com_icone = v.e.icon.aparece(OndeIcone::Botoes);
    let folga = v.e.home.espaco * escala;
    let colunas = match v.e.home.posicionar {
        Posicionar::Coluna => 1,
        Posicionar::Linha => prontos.len(),
        Posicionar::Grade => 2,
    }
    .max(1);
    // Em linha, três botões largos podem não caber: estreitam até caber.
    let cabe = (area.width() - 40.0 - folga * (colunas - 1) as f32) / colunas as f32;
    let largura = (BOTAO_INICIAL.x * escala).min(cabe.max(80.0));
    // Todos do mesmo tamanho: mede o maior, com uma cópia fora da tela.
    let mut medir = ui.new_child(UiBuilder::new().id_salt("medir").invisible());
    let montar = |b: &botoes::Pronto, ui: &mut Ui, minimo: Vec2| {
        Botao::novo(&b.texto)
            .com_icone(com_icone.then_some(b.icone))
            .icone_do_tema()
            .dica(b.dica.as_deref().unwrap_or_default())
            .escala(escala)
            .minimo(minimo / escala)
            .mostrar(ui)
    };
    let tamanho = prontos
        .iter()
        .fold(vec2(largura, BOTAO_INICIAL.y * escala), |maior, b| {
            maior.max(montar(b, &mut medir, Vec2::ZERO).rect.size())
        });
    let linhas = prontos.len().div_ceil(colunas);
    let grupo = vec2(
        tamanho.x * colunas as f32 + folga * (colunas - 1) as f32,
        tamanho.y * linhas as f32 + folga * linhas.saturating_sub(1) as f32,
    );
    let sobra = (area.size() - grupo - Vec2::splat(40.0)).max(Vec2::ZERO);
    let parte = |a: Alinhar| match a {
        Alinhar::Comeco => 0.0,
        Alinhar::Meio => 0.5,
        Alinhar::Fim => 1.0,
    };
    let origem = area.min
        + Vec2::splat(20.0)
        + sobra * vec2(parte(v.e.home.alinhar), parte(v.e.home.ajustar));
    let mut acao = None;
    for (i, b) in prontos.iter().enumerate() {
        let (linha, coluna) = (i / colunas, i % colunas);
        // O último sozinho numa grade fica no meio.
        let sozinho = colunas == 2 && i + 1 == prontos.len() && coluna == 0;
        let x = if sozinho {
            (grupo.x - tamanho.x) / 2.0
        } else {
            coluna as f32 * (tamanho.x + folga)
        };
        let em = origem + vec2(x, linha as f32 * (tamanho.y + folga));
        let mut filho = ui.new_child(
            UiBuilder::new()
                .id_salt(("inicio", i))
                .max_rect(Rect::from_min_size(em, tamanho))
                .layout(Layout::top_down(Align::Min)),
        );
        if montar(b, &mut filho, tamanho).clicked() {
            acao = Some(b.acao);
        }
    }
    acao
}

/// Identificador nativo da janela principal (o `HWND` no Windows, o `NSView` no macOS) e se ela
/// é do Wayland.
fn janela_nativa(cc: &eframe::CreationContext<'_>) -> (Option<isize>, bool) {
    match cc.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(win32)) => (Some(win32.hwnd.get()), false),
        Ok(RawWindowHandle::AppKit(appkit)) => (Some(appkit.ns_view.as_ptr() as isize), false),
        Ok(RawWindowHandle::Wayland(_)) => (None, true),
        _ => (None, false),
    }
}

impl eframe::App for App {
    /// Roda também com a janela minimizada ou escondida.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let visivel = !self.escondida && ctx.input(|i| i.viewport().minimized != Some(true));
        let na_tela = self.tela == Tela::Broadcast && self.editor.is_none();
        self.motor.cuidar(visivel && na_tela);
        self.assistir.cuidar(ctx);
        self.contar_novidades();
        self.cuidar_do_icone_da_janela(ctx);
        self.cuidar_do_icone(ctx);
        self.cuidar_do_fechar(ctx);
        let visual = self.tema.visual(Tela::Broadcast);
        self.overlays.cuidar(
            ctx,
            &self.perfil.borrow().configuracoes.overlays,
            &self.motor,
            &self.assistir,
            &visual,
        );
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.esconder_da_captura();
        self.atalho_do_tema(&ctx);
        // O editor nunca recebe o tema da pessoa: um tema ilegível tem que poder ser desfeito.
        let visual = if self.editor.is_some() {
            Editor::visual()
        } else {
            self.tema.visual(self.tela)
        };
        if !self
            .aplicado
            .as_ref()
            .is_some_and(|a| Rc::ptr_eq(a, &visual))
        {
            visual::aplicar_no_egui(&ctx, &visual);
            self.aplicado = Some(Rc::clone(&visual));
        }
        visual::usar(Rc::clone(&visual));
        let janela = ui.max_rect();
        let so_video =
            self.tela == Tela::Watch && self.editor.is_none() && self.assistir.so_video();
        let mut area = janela;
        if !so_video {
            let fundo = visual.fundo();
            ui.painter().rect_filled(
                janela,
                0,
                visual::cor(stream_tema::Cor::rgb(fundo.0[0], fundo.0[1], fundo.0[2])),
            );
            // A janela é retangular: cantos redondos mostrariam o que está atrás.
            let mut toda = visual.e.window.clone();
            toda.borda.raio = 0.0;
            toda.borda.sombras.retain(|s| s.interna);
            caixa(ui.painter(), janela, &toda, &visual);
            let (motor, tela) = (&mut self.motor, &mut self.tela);
            barra::mostrar(ui, janela, |ui| Self::meio_da_barra(motor, tela, ui));
            area.min.y += barra::ALTURA;
        }
        let mut conteudo = ui.new_child(
            UiBuilder::new()
                .id_salt("conteudo")
                .max_rect(area)
                .layout(Layout::top_down(Align::Min)),
        );
        let ui_ = &mut conteudo;
        if self.editor.is_some() {
            self.editar(ui_);
        } else {
            match self.tela {
                Tela::Start => self.inicio(ui_, area),
                Tela::Broadcast => {
                    if self.transmitir.ui(ui_, &mut self.motor) {
                        self.tela = Tela::Start;
                    }
                }
                Tela::Watch => {
                    if self.assistir.ui(ui_) {
                        self.tela = Tela::Start;
                    }
                }
                Tela::Settings => self.configurar(ui_),
            }
        }
        self.pergunta_ao_fechar(&ctx);
        // Sem as bordas do sistema, quem redimensiona é o app.
        let inteira = ctx.input(|i| {
            let v = i.viewport();
            v.maximized == Some(true) || v.fullscreen == Some(true)
        });
        if !cfg!(target_os = "macos") && !so_video && !inteira {
            pip::alcas_de_redimensionar(ui, janela);
        }
        self.overlays.janela(
            &ctx,
            &self.perfil.borrow().configuracoes.overlays,
            &self.tema.visual(Tela::Broadcast),
        );
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // Transparente por causa dos overlays; a janela principal pinta o próprio fundo.
        [0.0; 4]
    }
}
