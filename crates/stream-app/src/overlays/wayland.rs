//! Overlays no Wayland, pelo protocolo `wlr-layer-shell`.
//!
//! Uma thread própria, com a sua conexão ao compositor, desenha com o egui na memória (sem placa
//! de vídeo) e só quando o conteúdo muda. A região de clique é vazia: o mouse passa direto.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use eframe::egui::{
    self, Color32, ColorImage, ImageData, Pos2, Rect, TextureId, Vec2, epaint::Primitive,
};
use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState, Region};
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
    LayerSurfaceConfigure,
};
use smithay_client_toolkit::shm::{Shm, ShmHandler, slot::SlotPool};
use smithay_client_toolkit::{delegate_registry, registry_handlers};
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::{wl_output, wl_shm, wl_surface};
use wayland_client::{Connection, EventQueue, QueueHandle};

use super::{MARGEM, Quadro};
use crate::perfil::Canto;

/// De quanto em quanto tempo a thread atende o compositor quando nada muda.
const INTERVALO: Duration = Duration::from_millis(200);

/// A thread dos overlays. Fecha ao ser descartada (o canal se fecha).
pub struct Camada {
    manda: Sender<Vec<Quadro>>,
    morreu: Arc<AtomicBool>,
}

impl Camada {
    pub fn abrir() -> Self {
        let (manda, recebe) = mpsc::channel();
        let morreu = Arc::new(AtomicBool::new(false));
        let aviso = Arc::clone(&morreu);
        std::thread::spawn(move || {
            if rodar(&recebe).is_none() {
                aviso.store(true, Ordering::Release);
            }
        });
        Self { manda, morreu }
    }

    pub fn mostrar(&self, quadros: Vec<Quadro>) {
        let _ = self.manda.send(quadros);
    }

    /// O compositor não tem camadas ou a conexão caiu.
    pub fn morreu(&self) -> bool {
        self.morreu.load(Ordering::Acquire)
    }
}

struct Superficie {
    camada: LayerSurface,
    quadro: Quadro,
    tamanho: Vec2,
    escala: i32,
    configurada: bool,
    pendente: bool,
    fechada: bool,
}

struct Estado {
    registro: RegistryState,
    saidas: OutputState,
    shm: Shm,
    superficies: Vec<Superficie>,
}

/// `None` se não deu para usar o compositor; `Some` quando o app fecha os overlays.
fn rodar(recebe: &Receiver<Vec<Quadro>>) -> Option<()> {
    let conexao = Connection::connect_to_env().ok()?;
    let (globais, mut fila): (_, EventQueue<Estado>) = registry_queue_init(&conexao).ok()?;
    let qh = fila.handle();
    let compositor = CompositorState::bind(&globais, &qh).ok()?;
    let camadas = LayerShell::bind(&globais, &qh).ok()?;
    let shm = Shm::bind(&globais, &qh).ok()?;
    let mut memoria = SlotPool::new(512 * 256 * 4, &shm).ok()?;
    let mut estado = Estado {
        registro: RegistryState::new(&globais),
        saidas: OutputState::new(&globais, &qh),
        shm,
        superficies: Vec::new(),
    };
    // As fontes carregadas valem por thread: esta tem as suas.
    let mut tinta = Tinta::nova();
    loop {
        match recebe.recv_timeout(INTERVALO) {
            Ok(mut quadros) => {
                // Só o último interessa.
                while let Ok(q) = recebe.try_recv() {
                    quadros = q;
                }
                estado.arrumar(quadros, &mut tinta, &compositor, &camadas, &qh);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Some(()),
        }
        fila.roundtrip(&mut estado).ok()?;
        estado.superficies.retain(|s| !s.fechada);
        for s in &mut estado.superficies {
            if s.configurada && s.pendente {
                s.pendente = false;
                desenhar(s, &mut tinta, &mut memoria)?;
            }
        }
        conexao.flush().ok()?;
    }
}

const fn ancora(canto: Canto) -> Anchor {
    match canto {
        Canto::CimaEsquerda => Anchor::TOP.union(Anchor::LEFT),
        Canto::CimaMeio => Anchor::TOP,
        Canto::CimaDireita => Anchor::TOP.union(Anchor::RIGHT),
        Canto::BaixoEsquerda => Anchor::BOTTOM.union(Anchor::LEFT),
        Canto::BaixoMeio => Anchor::BOTTOM,
        Canto::BaixoDireita => Anchor::BOTTOM.union(Anchor::RIGHT),
    }
}

impl Estado {
    /// Cria, ajusta e fecha superfícies para ficar uma por quadro.
    fn arrumar(
        &mut self,
        quadros: Vec<Quadro>,
        tinta: &mut Tinta,
        compositor: &CompositorState,
        camadas: &LayerShell,
        qh: &QueueHandle<Self>,
    ) {
        self.superficies.truncate(quadros.len());
        let mut usados: Vec<(Canto, f32)> = Vec::new();
        for (i, quadro) in quadros.into_iter().enumerate() {
            let tamanho = tinta.medir(&quadro);
            // Dois no mesmo canto ficam um depois do outro.
            let desvio = usados
                .iter()
                .filter(|(c, _)| *c == quadro.canto)
                .map(|(_, y)| y + 8.0)
                .sum::<f32>();
            usados.push((quadro.canto, tamanho.y));
            if self.superficies.len() == i {
                let superficie = compositor.create_surface(qh);
                if let Ok(vazia) = Region::new(compositor) {
                    superficie.set_input_region(Some(vazia.wl_region()));
                }
                let camada = camadas.create_layer_surface(
                    qh,
                    superficie,
                    Layer::Overlay,
                    Some("stream-overlay"),
                    None,
                );
                camada.set_keyboard_interactivity(KeyboardInteractivity::None);
                self.superficies.push(Superficie {
                    camada,
                    quadro: quadro.clone(),
                    tamanho: Vec2::ZERO,
                    escala: 1,
                    configurada: false,
                    pendente: true,
                    fechada: false,
                });
            }
            let s = &mut self.superficies[i];
            s.camada.set_anchor(ancora(quadro.canto));
            let (m, d) = (MARGEM as i32, desvio as i32);
            s.camada.set_margin(m + d, m, m + d, m);
            if s.tamanho != tamanho {
                s.camada.set_size(tamanho.x as u32, tamanho.y as u32);
            }
            s.tamanho = tamanho;
            s.quadro = quadro;
            s.pendente = true;
            // A primeira vez é um pedido sem imagem; o compositor responde com `configure`.
            if !s.configurada {
                s.camada.commit();
            }
        }
    }

    fn achar(&mut self, superficie: &wl_surface::WlSurface) -> Option<&mut Superficie> {
        self.superficies
            .iter_mut()
            .find(|s| s.camada.wl_surface() == superficie)
    }
}

fn desenhar(s: &Superficie, tinta: &mut Tinta, memoria: &mut SlotPool) -> Option<()> {
    let (largura, altura) = (s.tamanho.x as i32 * s.escala, s.tamanho.y as i32 * s.escala);
    if largura <= 0 || altura <= 0 {
        return Some(());
    }
    let (imagem, tela) = memoria
        .create_buffer(largura, altura, largura * 4, wl_shm::Format::Argb8888)
        .ok()?;
    let pixels = tinta.pintar(&s.quadro, s.tamanho, s.escala as f32);
    for (destino, cor) in tela.as_chunks_mut::<4>().0.iter_mut().zip(&pixels) {
        // O Wayland quer pré-multiplicado, em ordem BGRA.
        let [r, g, b, a] = cor.to_array();
        destino.copy_from_slice(&[b, g, r, a]);
    }
    let superficie = s.camada.wl_surface();
    superficie.set_buffer_scale(s.escala);
    superficie.damage_buffer(0, 0, largura, altura);
    imagem.attach_to(superficie).ok()?;
    s.camada.commit();
    Some(())
}

/// Um egui sem janela, que desenha na memória.
struct Tinta {
    ctx: egui::Context,
    texturas: HashMap<TextureId, ColorImage>,
}

impl Tinta {
    fn nova() -> Self {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::visual::definicoes(&crate::temas::fontes()));
        let mut tinta = Self {
            ctx,
            texturas: HashMap::new(),
        };
        // As fontes só valem a partir do primeiro quadro.
        tinta.rodar(Vec2::splat(16.0), 1.0, |_| {});
        tinta
    }

    fn rodar(
        &mut self,
        tamanho: Vec2,
        escala: f32,
        desenho: impl Fn(&egui::Painter),
    ) -> Vec<Color32> {
        let entrada = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, tamanho)),
            viewports: std::iter::once((
                egui::ViewportId::ROOT,
                egui::ViewportInfo {
                    native_pixels_per_point: Some(escala),
                    ..Default::default()
                },
            ))
            .collect(),
            ..Default::default()
        };
        let mut saida = self.ctx.run_ui(entrada, |ui| desenho(ui.painter()));
        let mudancas = &saida.textures_delta.set;
        for (id, delta) in mudancas
            .iter()
            .flat_map(|(id, d)| d.iter().map(move |d| (id, d)))
        {
            let ImageData::Color(nova) = &delta.image;
            match (delta.pos, self.texturas.get_mut(id)) {
                (Some([x, y]), Some(textura)) => {
                    let [l, a] = nova.resolution();
                    for linha in 0..a {
                        let de = linha * l;
                        let para = (y + linha) * textura.resolution()[0] + x;
                        textura.pixels_mut()[para..para + l]
                            .copy_from_slice(&nova.pixels()[de..de + l]);
                    }
                }
                _ => {
                    self.texturas.insert(*id, ColorImage::clone(nova));
                }
            }
        }
        for id in &saida.textures_delta.free {
            self.texturas.remove(id);
        }
        // O epaint confere que as mudanças foram usadas.
        saida.textures_delta.clear();
        let (l, a) = ((tamanho.x * escala) as usize, (tamanho.y * escala) as usize);
        let mut pixels = vec![Color32::TRANSPARENT; l * a];
        for p in self.ctx.tessellate(saida.shapes, saida.pixels_per_point) {
            if let Primitive::Mesh(malha) = &p.primitive
                && let Some(textura) = self.texturas.get(&malha.texture_id)
            {
                rasterizar(&mut pixels, [l, a], malha, textura, escala);
            }
        }
        pixels
    }

    fn medir(&mut self, quadro: &Quadro) -> Vec2 {
        let medida = std::cell::Cell::new(Vec2::ZERO);
        self.rodar(Vec2::splat(16.0), 1.0, |p| medida.set(quadro.medir(p)));
        medida.get()
    }

    fn pintar(&mut self, quadro: &Quadro, tamanho: Vec2, escala: f32) -> Vec<Color32> {
        self.rodar(tamanho, escala, |p| {
            quadro.pintar(p, Rect::from_min_size(Pos2::ZERO, tamanho));
        })
    }
}

/// Pinta os triângulos de uma malha do egui, com a textura das letras.
fn rasterizar(
    pixels: &mut [Color32],
    [largura, altura]: [usize; 2],
    malha: &egui::Mesh,
    textura: &ColorImage,
    escala: f32,
) {
    let [tl, ta] = textura.resolution();
    for [a, b, c] in malha.triangles() {
        let v = [a, b, c].map(|i| malha.vertices[i as usize]);
        let p = v.map(|v| v.pos * escala);
        let area = (p[1] - p[0]).x * (p[2] - p[0]).y - (p[1] - p[0]).y * (p[2] - p[0]).x;
        if area.abs() < 1e-6 {
            continue;
        }
        let limite = |f: fn(f32, f32) -> f32, e: fn(Pos2) -> f32| f(f(e(p[0]), e(p[1])), e(p[2]));
        let x0 = limite(f32::min, |p| p.x).floor().max(0.0) as usize;
        let y0 = limite(f32::min, |p| p.y).floor().max(0.0) as usize;
        let x1 = (limite(f32::max, |p| p.x).ceil().max(0.0) as usize).min(largura);
        let y1 = (limite(f32::max, |p| p.y).ceil().max(0.0) as usize).min(altura);
        for y in y0..y1 {
            for x in x0..x1 {
                let q = egui::pos2(x as f32 + 0.5, y as f32 + 0.5);
                let lado = |i: usize, j: usize| {
                    let (d, e) = (p[j] - p[i], q - p[i]);
                    (d.x * e.y - d.y * e.x) / area
                };
                let pesos = [lado(1, 2), lado(2, 0), lado(0, 1)];
                // O lado comum de dois triângulos conta uma vez só: senão a cor dobraria ali.
                let dentro = (0..3).all(|i| {
                    let d = (p[(i + 2) % 3] - p[(i + 1) % 3]) * area.signum();
                    pesos[i] > 0.0 || (pesos[i] == 0.0 && (d.y < 0.0 || (d.y == 0.0 && d.x > 0.0)))
                });
                if !dentro {
                    continue;
                }
                let soma =
                    |f: &dyn Fn(usize) -> f32| -> f32 { (0..3).map(|i| pesos[i] * f(i)).sum() };
                let (u, w) = (soma(&|i| v[i].uv.x), soma(&|i| v[i].uv.y));
                let tx = ((u * tl as f32) as usize).min(tl.saturating_sub(1));
                let ty = ((w * ta as f32) as usize).min(ta.saturating_sub(1));
                let letra = textura.pixels()[ty * tl + tx].to_array();
                let mut cor = [0.0_f32; 4];
                for (k, c) in cor.iter_mut().enumerate() {
                    *c = soma(&|i| f32::from(v[i].color.to_array()[k])) * f32::from(letra[k])
                        / 255.0;
                }
                let resto = 1.0 - cor[3] / 255.0;
                let atras = &mut pixels[y * largura + x];
                let antes = atras.to_array();
                let nova: [u8; 4] =
                    std::array::from_fn(|k| (cor[k] + f32::from(antes[k]) * resto).round() as u8);
                *atras = Color32::from_rgba_premultiplied(nova[0], nova[1], nova[2], nova[3]);
            }
        }
    }
}

impl CompositorHandler for Estado {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        superficie: &wl_surface::WlSurface,
        escala: i32,
    ) {
        if let Some(s) = self.achar(superficie) {
            s.escala = escala.clamp(1, 4);
            s.pendente = true;
        }
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl LayerShellHandler for Estado {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, camada: &LayerSurface) {
        if let Some(s) = self.achar(camada.wl_surface()) {
            s.fechada = true;
        }
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        camada: &LayerSurface,
        _: LayerSurfaceConfigure,
        _: u32,
    ) {
        if let Some(s) = self.achar(camada.wl_surface()) {
            s.configurada = true;
            s.pendente = true;
        }
    }
}

impl OutputHandler for Estado {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.saidas
    }

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl ShmHandler for Estado {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for Estado {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registro
    }

    registry_handlers![OutputState];
}

delegate_registry!(Estado);
smithay_client_toolkit::delegate_dispatch2!(Estado);

#[cfg(test)]
mod testes {
    use super::*;
    use crate::perfil::Overlay;
    use crate::visual::icones::Icone;

    #[test]
    fn desenha_na_memoria() {
        let v = crate::visual::padrao(stream_tema::Tela::Broadcast);
        let quadro = Quadro::novo(
            &Overlay::default(),
            vec![(Icone::Pessoa, "Bruno".into(), None)],
            &v,
        );
        let mut tinta = Tinta::nova();
        let tamanho = tinta.medir(&quadro);
        assert!(tamanho.x > 40.0 && tamanho.y > 20.0, "{tamanho:?}");
        let pixels = tinta.pintar(&quadro, tamanho, 2.0);
        assert_eq!(pixels.len(), (tamanho.x * tamanho.y * 4.0) as usize);
        // Canto redondo transparente, fundo a 75 % e letras claras por cima.
        assert_eq!(pixels[0].a(), 0);
        let claros = pixels.iter().filter(|c| c.r() > 180).count();
        assert!(claros > 40, "{claros}");
        let meio = pixels[(tamanho.x * 2.0) as usize * 8 + 60].a();
        assert!((185..=197).contains(&meio), "{meio}");
    }
}
