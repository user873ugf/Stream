//! Fundos, bordas e sombras do tema.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui::{
    self, Color32, ColorImage, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, StrokeKind,
    TextureHandle, TextureOptions, Vec2, epaint::RectShape, pos2, vec2,
};
use stream_tema::{Borda, Caixa, Cor, Fundo, Pintura, TamanhoDaImagem, TipoDeBorda};

use super::{Visual, cor};

/// A imagem do tema, já conferida e reduzida, e as versões desfocadas dela.
pub struct Imagem {
    original: image::RgbaImage,
    prontas: RefCell<HashMap<u8, TextureHandle>>,
}

impl Imagem {
    pub fn nova(original: image::RgbaImage) -> Self {
        Self {
            original,
            prontas: RefCell::new(HashMap::new()),
        }
    }

    pub fn original(&self) -> &image::RgbaImage {
        &self.original
    }

    fn textura(&self, ctx: &egui::Context, desfoque: f32) -> TextureHandle {
        let chave = desfoque.round().clamp(0.0, 30.0) as u8;
        if let Some(t) = self.prontas.borrow().get(&chave) {
            return t.clone();
        }
        let pronta = if chave == 0 {
            self.original.clone()
        } else {
            // O desfoque esconde os detalhes: numa cópia pequena sai igual e muito mais rápido.
            let menor = image::imageops::thumbnail(
                &self.original,
                self.original.width().clamp(1, 480),
                (self.original.height() * 480 / self.original.width().max(480)).max(1),
            );
            image::imageops::fast_blur(&menor, f32::from(chave) * 0.4)
        };
        let textura = ctx.load_texture(
            format!("tema {chave}"),
            ColorImage::from_rgba_unmultiplied(
                [pronta.width() as usize, pronta.height() as usize],
                &pronta,
            ),
            TextureOptions::LINEAR_REPEAT,
        );
        let mut prontas = self.prontas.borrow_mut();
        // Arrastar o controle do desfoque passa por muitos valores: não guarda todos.
        if prontas.len() >= 4 {
            prontas.clear();
        }
        prontas.insert(chave, textura.clone());
        textura
    }
}

fn interpolar(cores: &[Cor], t: f32) -> Cor {
    let ultimo = cores.len() - 1;
    let x = t.clamp(0.0, 1.0) * ultimo as f32;
    let i = (x as usize).min(ultimo.saturating_sub(1));
    cores[i].misturar(cores[(i + 1).min(ultimo)], x - i as f32)
}

/// Lado das texturas de degradê e, em pontos, dos quadradinhos dos padrões.
const LADO: usize = 128;
const PASSO: f32 = 16.0;

/// Textura de um degradê (na proporção do lugar) ou de um padrão que se repete.
fn textura(ctx: &egui::Context, pintura: &Pintura, tamanho: Vec2) -> Option<TextureHandle> {
    let proporcao = (tamanho.x / tamanho.y.max(1.0)).clamp(0.05, 20.0);
    // Arredonda, para uma janela sendo esticada não criar uma textura por quadro.
    let proporcao = (proporcao.ln() * 8.0).round() / 8.0;
    let degrade = matches!(pintura, Pintura::Linear { .. } | Pintura::Radial(_));
    let chave = egui::Id::unique((
        "pintura",
        pintura.escrever(),
        if degrade { proporcao.to_bits() } else { 0 },
    ));
    type Guardadas = Arc<egui::mutex::Mutex<HashMap<egui::Id, TextureHandle>>>;
    let guardadas = ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Guardadas>(egui::Id::unique("pinturas"))
            .clone()
    });
    if let Some(t) = guardadas.lock().get(&chave) {
        return Some(t.clone());
    }
    let proporcao = proporcao.exp();
    let ponto: Box<dyn Fn(f32, f32) -> Cor> = match pintura {
        Pintura::Cor(_) | Pintura::Imagem => return None,
        Pintura::Linear { graus, cores } => {
            // Como no CSS: a linha do degradê passa pelo meio e alcança os cantos.
            let (seno, cosseno) = graus.to_radians().sin_cos();
            let (w, h) = (proporcao, 1.0);
            let comprimento = (w * seno).abs() + (h * cosseno).abs();
            Box::new(move |x, y| {
                let (dx, dy) = ((x - 0.5) * w, (y - 0.5) * h);
                interpolar(cores, 0.5 + (dx * seno - dy * cosseno) / comprimento)
            })
        }
        Pintura::Radial(cores) => Box::new(move |x, y| {
            let (dx, dy) = ((x - 0.5) * proporcao, y - 0.5);
            let canto = (0.25 * proporcao * proporcao + 0.25).sqrt();
            interpolar(cores, (dx * dx + dy * dy).sqrt() / canto)
        }),
        Pintura::Pontos(a, b) => Box::new(move |x, y| {
            let d = ((x - 0.5).powi(2) + (y - 0.5).powi(2)).sqrt() * PASSO;
            a.misturar(*b, 2.0 - d)
        }),
        Pintura::Grade(a, b) => Box::new(move |x, y| if x.min(y) * PASSO < 0.75 { *b } else { *a }),
        Pintura::Listras(a, b) => Box::new(move |x, y| if (x + y).fract() < 0.5 { *a } else { *b }),
    };
    let pixels = (0..LADO * LADO)
        .map(|i| {
            let f = |v: usize| (v as f32 + 0.5) / LADO as f32;
            cor(ponto(f(i % LADO), f(i / LADO)))
        })
        .collect();
    let nova = ctx.load_texture(
        "pintura",
        ColorImage::new([LADO, LADO], pixels),
        if degrade {
            TextureOptions::LINEAR
        } else {
            TextureOptions::LINEAR_REPEAT
        },
    );
    let mut guardadas = guardadas.lock();
    if guardadas.len() >= 64 {
        guardadas.clear();
    }
    guardadas.insert(chave, nova.clone());
    Some(nova)
}

/// Formas a desenhar, na ordem. Juntar antes permite pintar uma caixa atrás do que já foi posto.
struct Formas<'a> {
    ctx: &'a egui::Context,
    formas: Vec<Shape>,
}

impl Formas<'_> {
    fn add(&mut self, forma: impl Into<Shape>) {
        self.formas.push(forma.into());
    }

    fn rect_filled(&mut self, area: Rect, raio: CornerRadius, c: Color32) {
        self.add(Shape::rect_filled(area, raio, c));
    }

    fn rect_stroke(&mut self, area: Rect, raio: CornerRadius, traco: Stroke, onde: StrokeKind) {
        self.add(Shape::rect_stroke(area, raio, traco, onde));
    }

    fn line_segment(&mut self, pontas: [Pos2; 2], traco: Stroke) {
        self.add(Shape::line_segment(pontas, traco));
    }
}

/// Pinta um fundo dentro de `area`, com os cantos arredondados.
fn fundo(s: &mut Formas<'_>, area: Rect, f: &Fundo, raio: f32, visual: &Visual) {
    let raio = CornerRadius::same(raio.min(area.size().min_elem() / 2.0).max(0.0) as u8);
    let opaco = |c: Color32| c.gamma_multiply(f.opacidade);
    let inteira = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
    let (id, uv) = match &f.pintura {
        Pintura::Cor(c) => {
            s.rect_filled(area, raio, opaco(cor(*c)));
            escurecer(s, area, raio, f);
            return;
        }
        Pintura::Imagem => {
            let Some(imagem) = &visual.imagem else {
                s.rect_filled(area, raio, opaco(Color32::from_rgb(0x27, 0x40, 0x6b)));
                escurecer(s, area, raio, f);
                return;
            };
            let textura = imagem.textura(s.ctx, f.desfoque);
            let real = vec2(
                imagem.original.width() as f32,
                imagem.original.height() as f32,
            );
            let razao = area.size() / real;
            let uv = match f.tamanho {
                TamanhoDaImagem::Repetir => {
                    // Cada cópia com 160 pontos de largura.
                    let cada = vec2(160.0, 160.0 * real.y / real.x);
                    Rect::from_min_size(Pos2::ZERO, area.size() / cada)
                }
                TamanhoDaImagem::Cobrir => {
                    let visto = razao / razao.max_elem();
                    Rect::from_center_size(pos2(0.5, 0.5), visto)
                }
                TamanhoDaImagem::Caber => {
                    // Cabe inteira, no meio; em volta fica a cor do painel.
                    s.rect_filled(area, raio, opaco(cor(visual.painel())));
                    let dentro = Rect::from_center_size(area.center(), real * razao.min_elem());
                    s.add(
                        RectShape::filled(dentro, CornerRadius::ZERO, opaco(Color32::WHITE))
                            .with_texture(textura.id(), inteira),
                    );
                    escurecer(s, area, raio, f);
                    return;
                }
            };
            (textura.id(), uv)
        }
        outra => {
            let Some(t) = textura(s.ctx, outra, area.size()) else {
                return;
            };
            let degrade = matches!(outra, Pintura::Linear { .. } | Pintura::Radial(_));
            let uv = if degrade {
                inteira
            } else {
                Rect::from_min_size(Pos2::ZERO, area.size() / PASSO)
            };
            (t.id(), uv)
        }
    };
    s.add(RectShape::filled(area, raio, opaco(Color32::WHITE)).with_texture(id, uv));
    escurecer(s, area, raio, f);
}

fn escurecer(s: &mut Formas<'_>, area: Rect, raio: CornerRadius, f: &Fundo) {
    if f.escurecer > 0.0 {
        s.rect_filled(
            area,
            raio,
            Color32::from_black_alpha((f.escurecer * f.opacidade * 255.0) as u8),
        );
    }
}

/// Contorno de um retângulo de cantos arredondados, em pontos seguidos.
fn contorno(area: Rect, raio: f32) -> Vec<Pos2> {
    let raio = raio.min(area.size().min_elem() / 2.0).max(0.0);
    let dentro = area.shrink(raio);
    let mut pontos = Vec::new();
    for (canto, inicio) in [
        (dentro.right_top(), -90.0_f32),
        (dentro.right_bottom(), 0.0),
        (dentro.left_bottom(), 90.0),
        (dentro.left_top(), 180.0),
    ] {
        for i in 0..=6 {
            let a = (inicio + 15.0 * i as f32).to_radians();
            pontos.push(canto + raio * vec2(a.cos(), a.sin()));
        }
    }
    pontos.push(pontos[0]);
    pontos
}

/// Sombras de fora, antes do fundo.
fn sombras_de_fora(s: &mut Formas<'_>, area: Rect, b: &Borda) {
    for m in b.sombras.iter().filter(|m| !m.interna) {
        let sombra = egui::Shadow {
            offset: [m.x as i8, m.y as i8],
            blur: m.desfoque as u8,
            spread: m.espalhar.max(0.0) as u8,
            color: cor(m.cor),
        };
        s.add(sombra.as_shape(area, CornerRadius::same(b.raio as u8)));
    }
}

/// A borda e o relevo de dentro, depois do fundo.
fn borda(s: &mut Formas<'_>, area: Rect, b: &Borda) {
    let raio = b.raio.min(area.size().min_elem() / 2.0);
    for m in b.sombras.iter().filter(|m| m.interna) {
        // Relevo: uma faixa fina no lado de onde a sombra vem.
        let grossura = m.x.abs().max(m.y.abs()).max(1.0) + m.desfoque * 0.25;
        let folga = raio * 0.6;
        let (a, z) = if m.y.abs() >= m.x.abs() {
            let y = if m.y >= 0.0 {
                area.top() + grossura / 2.0
            } else {
                area.bottom() - grossura / 2.0
            };
            (pos2(area.left() + folga, y), pos2(area.right() - folga, y))
        } else {
            let x = if m.x >= 0.0 {
                area.left() + grossura / 2.0
            } else {
                area.right() - grossura / 2.0
            };
            (pos2(x, area.top() + folga), pos2(x, area.bottom() - folga))
        };
        s.line_segment([a, z], Stroke::new(grossura, cor(m.cor)));
    }
    let espessura = b.visivel();
    if espessura <= 0.0 {
        return;
    }
    let traco = Stroke::new(espessura, cor(b.cor));
    let raio_do_canto = CornerRadius::same(raio.max(0.0) as u8);
    match b.tipo {
        TipoDeBorda::Nenhuma => {}
        TipoDeBorda::Lisa => {
            s.rect_stroke(area, raio_do_canto, traco, StrokeKind::Inside);
        }
        TipoDeBorda::Dupla => {
            let fino = Stroke::new((espessura / 3.0).max(1.0), cor(b.cor));
            s.rect_stroke(area, raio_do_canto, fino, StrokeKind::Inside);
            let dentro = area.shrink(espessura - fino.width);
            let raio = CornerRadius::same((raio - espessura + fino.width).max(0.0) as u8);
            s.rect_stroke(dentro, raio, fino, StrokeKind::Inside);
        }
        TipoDeBorda::Tracejada => {
            let linha = contorno(area.shrink(espessura / 2.0), raio - espessura / 2.0);
            let passo = (espessura * 3.0).max(5.0);
            s.formas
                .extend(Shape::dashed_line(&linha, traco, passo, passo * 0.7));
        }
        TipoDeBorda::Pontilhada => {
            let linha = contorno(area.shrink(espessura / 2.0), raio - espessura / 2.0);
            s.formas.extend(Shape::dotted_line(
                &linha,
                cor(b.cor),
                (espessura * 2.0).max(3.0),
                espessura / 2.0,
            ));
        }
    }
}

/// Uma caixa inteira: sombra, fundo e borda.
pub fn formas_da_caixa(ctx: &egui::Context, area: Rect, c: &Caixa, visual: &Visual) -> Vec<Shape> {
    let mut formas = Formas {
        ctx,
        formas: Vec::new(),
    };
    let s = &mut formas;
    sombras_de_fora(s, area, &c.borda);
    fundo(s, area, &c.fundo, c.borda.raio, visual);
    borda(s, area, &c.borda);
    formas.formas
}

pub fn caixa(p: &Painter, area: Rect, c: &Caixa, visual: &Visual) {
    p.extend(formas_da_caixa(p.ctx(), area, c, visual));
}

/// Só a borda, para o que já tem o próprio conteúdo (o vídeo).
pub fn so_borda(p: &Painter, area: Rect, b: &Borda) {
    let mut formas = Formas {
        ctx: p.ctx(),
        formas: Vec::new(),
    };
    borda(&mut formas, area, b);
    p.extend(formas.formas);
}
