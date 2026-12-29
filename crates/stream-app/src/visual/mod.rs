//! A cara do app: o tema em uso, traduzido em cores, letras e caixas para o egui.
//!
//! Toda tela pede as medidas e cores a [`atual`]. O editor de temas desenha a prévia trocando o
//! visual por um instante, com [`com`].

pub mod componentes;
mod fontes;
pub mod icones;
mod pintura;

use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui::{self, Color32, FontFamily, FontId, TextFormat, text::LayoutJob};
use stream_tema::botoes::Botoes;
use stream_tema::{Cor, Estilos, Folha, Fonte, LetrasEm, Tela};

pub use fontes::{MAXIMO_DA_FONTE, conferir, conhecida, definicoes, nome_da_fonte};
pub use pintura::{Imagem, caixa, formas_da_caixa, so_borda};

/// Tudo o que uma tela precisa para se desenhar.
pub struct Visual {
    pub e: Estilos,
    /// Quanto os botões da tela inicial crescem com a janela.
    pub escala: f32,
    pub imagem: Option<Rc<Imagem>>,
    pub botoes: Rc<Botoes>,
}

impl Visual {
    pub fn novo(folha: &Folha, tela: Tela, imagem: Option<Rc<Imagem>>) -> Self {
        Self {
            e: folha.estilos(Some(tela)),
            escala: 1.0,
            imagem,
            botoes: Rc::default(),
        }
    }

    /// Cor do texto principal.
    pub fn texto(&self) -> Color32 {
        cor(self.e.heading.cor)
    }

    /// Texto de apoio.
    pub fn apagado(&self) -> Color32 {
        cor(self.e.text.cor)
    }

    /// A cor cheia mais próxima do fundo da janela.
    pub fn fundo(&self) -> Cor {
        self.e
            .window
            .fundo
            .cores()
            .first()
            .copied()
            .unwrap_or(Cor::rgb(28, 28, 30))
    }

    pub fn painel(&self) -> Cor {
        self.e
            .panel
            .fundo
            .cores()
            .first()
            .copied()
            .unwrap_or_else(|| self.fundo())
    }

    pub fn botao(&self) -> Cor {
        self.e
            .button
            .1
            .fundo
            .cores()
            .first()
            .copied()
            .unwrap_or_else(|| self.painel())
    }

    /// Botão com o mouse em cima.
    pub fn sobre(&self) -> Cor {
        self.botao().misturar(self.e.button.0.cor, 0.09)
    }

    pub fn linha(&self) -> Color32 {
        cor(self.e.panel.borda.cor)
    }

    pub fn escuro(&self) -> bool {
        self.fundo().contraste(Cor::rgb(255, 255, 255)) > 4.5
    }

    /// Aviso (laranja), legível no painel.
    pub fn alerta(&self) -> Color32 {
        cor(self.legivel(Cor::rgb(0xff, 0xb3, 0x40), Cor::rgb(0x8a, 0x4b, 0x00)))
    }

    /// "Ao vivo" e ações de encerrar.
    pub fn vivo(&self) -> Color32 {
        cor(self.legivel(Cor::rgb(0xff, 0x6b, 0x5e), Cor::rgb(0xc2, 0x25, 0x1a)))
    }

    /// Tudo certo (verde).
    pub fn certo(&self) -> Color32 {
        cor(self.legivel(Cor::rgb(0x5f, 0xd3, 0x8d), Cor::rgb(0x12, 0x6b, 0x38)))
    }

    /// A primeira se der para ler no painel; senão, a segunda.
    fn legivel(&self, clara: Cor, escura: Cor) -> Cor {
        let painel = self.painel();
        if clara.contraste(painel) >= escura.contraste(painel) {
            clara
        } else {
            escura
        }
    }
}

thread_local! {
    static ATUAL: RefCell<Rc<Visual>> = RefCell::new(Rc::new(padrao(Tela::Start)));
}

/// O tema de fábrica, usado também pelas telas que nunca recebem o tema da pessoa.
pub fn padrao(tela: Tela) -> Visual {
    Visual::novo(&stream_tema::Pronto::Escuro.folha(), tela, None)
}

pub fn atual() -> Rc<Visual> {
    ATUAL.with(|v| Rc::clone(&v.borrow()))
}

/// Troca o visual das próximas telas.
pub fn usar(visual: Rc<Visual>) {
    ATUAL.with(|v| *v.borrow_mut() = visual);
}

/// Desenha com outro visual e volta ao de antes.
pub fn com<R>(visual: Rc<Visual>, desenhar: impl FnOnce() -> R) -> R {
    let antes = ATUAL.with(|v| v.replace(visual));
    let saida = desenhar();
    usar(antes);
    saida
}

pub fn cor(c: Cor) -> Color32 {
    let [r, g, b, a] = c.0;
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

/// Formato de texto de uma fonte do tema, com o peso certo.
pub fn formato(fonte: &Fonte, tamanho: f32, c: Color32) -> TextFormat {
    let mut formato = TextFormat::simple(
        FontId::new(tamanho, FontFamily::Name(nome_da_fonte(&fonte.familia))),
        c,
    );
    formato.italics = fonte.italico;
    formato.extra_letter_spacing = fonte.espaco;
    formato.valign = egui::Align::Center;
    formato.coords.push("wght", f32::from(fonte.peso));
    if fonte.familia == "Inter" {
        formato.coords.push("opsz", tamanho.clamp(14.0, 32.0));
    }
    formato
}

fn letras(texto: &str, letras: LetrasEm) -> String {
    match letras {
        LetrasEm::Normal => texto.to_string(),
        LetrasEm::Maiusculas => texto.to_uppercase(),
        LetrasEm::Minusculas => texto.to_lowercase(),
    }
}

/// Texto pronto para medir ou desenhar.
pub fn trabalho(texto: &str, fonte: &Fonte, tamanho: f32, c: Color32) -> LayoutJob {
    LayoutJob::single_section(letras(texto, fonte.letras), formato(fonte, tamanho, c))
}

/// Passa o visual para os componentes do próprio egui (campos, dicas, menus, barras).
pub fn aplicar_no_egui(ctx: &egui::Context, visual: &Visual) {
    let mut estilo = (*ctx.global_style()).clone();
    let v = &mut estilo.visuals;
    *v = if visual.escuro() {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    let (painel, botao, sobre) = (
        cor(visual.painel()),
        cor(visual.botao()),
        cor(visual.sobre()),
    );
    let raio = egui::CornerRadius::same(visual.e.button.1.borda.raio.min(12.0) as u8);
    let traco = |c| egui::Stroke::new(1.0, c);
    v.override_text_color = None;
    v.window_fill = painel;
    v.panel_fill = Color32::TRANSPARENT;
    v.window_stroke = traco(visual.linha());
    v.window_corner_radius = egui::CornerRadius::same(12);
    v.menu_corner_radius = egui::CornerRadius::same(12);
    v.extreme_bg_color = cor(visual.fundo().misturar(visual.painel(), 0.3));
    v.text_edit_bg_color = Some(botao);
    v.faint_bg_color = botao;
    v.warn_fg_color = visual.alerta();
    v.error_fg_color = visual.vivo();
    v.hyperlink_color = visual.texto();
    v.selection.bg_fill = cor(visual.botao().misturar(Cor::rgb(0x4d, 0x8d, 0xff), 0.55));
    v.selection.stroke = traco(visual.texto());
    v.slider_trailing_fill = true;
    for (w, fundo) in [
        (&mut v.widgets.noninteractive, painel),
        (&mut v.widgets.inactive, botao),
        (&mut v.widgets.hovered, sobre),
        (&mut v.widgets.active, sobre),
        (&mut v.widgets.open, sobre),
    ] {
        w.bg_fill = fundo;
        w.weak_bg_fill = fundo;
        w.bg_stroke = egui::Stroke::NONE;
        w.fg_stroke = traco(visual.texto());
        w.corner_radius = raio;
        w.expansion = 0.0;
    }
    v.widgets.noninteractive.bg_stroke = traco(visual.linha());
    v.widgets.noninteractive.fg_stroke = traco(visual.apagado());
    let familia = FontFamily::Name(nome_da_fonte(&visual.e.text.familia));
    let tamanho = visual.e.text.tamanho;
    for (nome, id) in &mut estilo.text_styles {
        id.size = match nome {
            egui::TextStyle::Small => tamanho - 1.0,
            egui::TextStyle::Heading => visual.e.heading.tamanho,
            _ => tamanho,
        };
        if *nome != egui::TextStyle::Monospace {
            id.family = familia.clone();
        }
    }
    estilo.spacing.item_spacing = egui::vec2(8.0, 8.0);
    estilo.spacing.button_padding = egui::vec2(12.0, 8.0);
    estilo.spacing.interact_size.y = 30.0;
    estilo.spacing.menu_margin = egui::Margin::same(8);
    ctx.set_global_style(estilo);
}
