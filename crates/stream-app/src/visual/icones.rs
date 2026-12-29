//! Ícones desenhados com traços, para seguirem a cor, o tamanho e o estilo do tema.
//!
//! Cada um é um caminho como os do SVG, numa grade de 24 × 24.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use eframe::egui::{Color32, Mesh, Painter, Pos2, Rect, Shape, Stroke, pos2};
use stream_tema::{EstiloDeIcone, Glifo};

macro_rules! icones {
    ($($nome:ident = $caminho:literal),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Icone { $($nome),+ }

        impl Icone {
            #[cfg(test)]
            const TODOS: &'static [Icone] = &[$(Icone::$nome),+];

            const fn caminho(self) -> &'static str {
                match self { $(Icone::$nome => $caminho),+ }
            }
        }
    };
}

icones!(
    Tv = "M3 5h18v12H3zM8 21h8M12 17v4",
    Antena = "M12 10a2 2 0 1 0 .01 0M12 14v7M7.5 14.5a6 6 0 0 1 0-8M16.5 14.5a6 6 0 0 0 0-8M4.5 17.5a10 10 0 0 1 0-14M19.5 17.5a10 10 0 0 0 0-14",
    Play = "M7 4l13 8-13 8z",
    Olho = "M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12zM12 9a3 3 0 1 0 .01 0",
    Engrenagem = "M12 9a3 3 0 1 0 .01 0M12 2v4M12 18v4M2 12h4M18 12h4M5 5l2.8 2.8M16.2 16.2L19 19M19 5l-2.8 2.8M7.8 16.2L5 19",
    Ajustes = "M4 7h8M18 7h2M15 4a3 3 0 1 0 .01 0M4 17h2M12 17h8M9 14a3 3 0 1 0 .01 0",
    Raio = "M13 2L4 14h7l-1 8 9-12h-7z",
    Casa = "M3 11l9-8 9 8v10h-6v-6H9v6H3z",
    Pessoa = "M12 4a4 4 0 1 0 .01 0M4 21a8 8 0 0 1 16 0z",
    Estrela = "M12 2l3 7 7 .6-5.3 4.7 1.6 7.2L12 17.6 5.7 21.5l1.6-7.2L2 9.6 9 9z",
    Coracao = "M12 21S3 15 3 8.5A4.8 4.8 0 0 1 12 6a4.8 4.8 0 0 1 9 2.5C21 15 12 21 12 21z",
    Fone = "M4 14v-2a8 8 0 0 1 16 0v2M4 14h4v7H4zM16 14h4v7h-4z",
    Voltar = "M15 5l-7 7 7 7",
    Fechar = "M6 6l12 12M18 6L6 18",
    Baixo = "M6 9l6 6 6-6",
    Cima = "M6 15l6-6 6 6",
    Direita = "M9 6l6 6-6 6",
    Copiar = "M9 9h11v11H9zM5 15H4V4h11v1",
    Certo = "M5 12.5l4.5 4.5L19 7.5",
    Pausar = "M7 5h3v14H7zM14 5h3v14h-3z",
    Parar = "M6 6h12v12H6z",
    Janela = "M3 5h18v14H3zM3 9h18",
    Info = "M12 3a9 9 0 1 0 .01 0M12 11v6M12 7.5v.01",
    Alerta = "M12 3L2 20h20zM12 10v4M12 17v.01",
    Som = "M4 9h4l5-4v14l-5-4H4zM16.500 9a4 4 0 0 1 0 6M19 6.500a8 8 0 0 1 0 11",
    Mudo = "M4 9h4l5-4v14l-5-4H4zM17 9.500l5 5M22 9.500l-5 5",
    TelaCheia = "M4 9V4h5M15 4h5v5M20 15v5h-5M9 20H4v-5",
    Pip = "M3 5h18v14H3zM12 12h7v5h-7z",
    Selecionar = "M6 3l12 9-6 1 3.500 6.500-2.500 1.300L9.500 14.500 6 18z",
    Apontar = "M12 8a4 4 0 1 0 .01 0M12 2v3M12 19v3M2 12h3M19 12h3",
    Lapis = "M4 20l1-4L16 5l3 3L8 19zM14 7l3 3",
    MarcaTexto = "M9 14l-3 3 2 2h3l2-2M9 14l7-10 5 4-8 9zM4 22h16",
    Linha = "M5 19L19 5",
    Seta = "M5 19L19 5M11 5h8v8",
    Retangulo = "M4 6h16v12H4z",
    Circulo = "M12 4a8 8 0 1 0 .01 0",
    Texto = "M5 7V5h14v2M12 5v14M9 19h6",
    Borracha = "M8 20l-5-5L14 4l6 6-10 10zM9 9l6 6M8 20h12",
    Desfazer = "M8 5L4 9l4 4M4 9h10a5 5 0 0 1 0 10h-4",
    Limpar = "M4 7h16M9 7V4h6v3M6 7l1 14h10l1-14M10 11v6M14 11v6",
    Cadeado = "M5 11h14v10H5zM8 11V7a4 4 0 0 1 8 0v4",
    Aberto = "M5 11h14v10H5zM8 11V7a4 4 0 0 1 7.500-2",
    Pessoas = "M9 5a3.500 3.500 0 1 0 .01 0M2.500 20a6.500 6.500 0 0 1 13 0zM16 5.500a3.500 3.500 0 0 1 0 6.500M18 14a6.500 6.500 0 0 1 3.500 6",
    Organizar = "M3 4h18v16H3zM9 4v16M9 14h12",
    Mais = "M12 5v14M5 12h14",
    Sino = "M6 17V11a6 6 0 0 1 12 0v6l2 2H4zM10 21h4",
    Minimizar = "M5 12h14",
    Paleta = "M12 3a9 9 0 0 0 0 18c2 0 2-1.500 1.500-2.500S14 16 16 16h2a3 3 0 0 0 3-3c0-6-4-10-9-10zM7.500 11v.01M11 7.500v.01M15.500 8.500v.01",
    Globo = "M12 3a9 9 0 1 0 .01 0M3 12h18M12 3c3.500 3 3.500 15 0 18M12 3c-3.500 3-3.500 15 0 18",
    Arquivo = "M6 3h8l5 5v13H6zM14 3v5h5",
    Camadas = "M12 3l9 5-9 5-9-5zM3 12.500l9 5 9-5M3 17l9 5 9-5",
);

impl From<Glifo> for Icone {
    fn from(g: Glifo) -> Self {
        match g {
            Glifo::Tv => Icone::Tv,
            Glifo::Antena => Icone::Antena,
            Glifo::Play => Icone::Play,
            Glifo::Olho => Icone::Olho,
            Glifo::Engrenagem => Icone::Engrenagem,
            Glifo::Ajustes => Icone::Ajustes,
            Glifo::Raio => Icone::Raio,
            Glifo::Casa => Icone::Casa,
            Glifo::Pessoa => Icone::Pessoa,
            Glifo::Estrela => Icone::Estrela,
            Glifo::Coracao => Icone::Coracao,
            Glifo::Fone => Icone::Fone,
        }
    }
}

/// Um pedaço contínuo do desenho, em linhas retas curtas.
struct Traco {
    pontos: Vec<Pos2>,
    fechado: bool,
}

/// Lê números do caminho, com os atalhos do SVG ("-3-4", ".5.5").
fn numeros(texto: &str) -> Vec<f32> {
    let mut saida = Vec::new();
    let mut atual = String::new();
    let mut fechar = |atual: &mut String| {
        if let Ok(v) = atual.parse() {
            saida.push(v);
        }
        atual.clear();
    };
    for c in texto.chars() {
        match c {
            '-' => {
                fechar(&mut atual);
                atual.push(c);
            }
            '.' if atual.contains('.') => {
                fechar(&mut atual);
                atual.push(c);
            }
            '0'..='9' | '.' => atual.push(c),
            _ => fechar(&mut atual),
        }
    }
    fechar(&mut atual);
    saida
}

/// Arco circular do SVG (`a r r 0 grande sentido x y`), em pontos.
fn arco(de: Pos2, ate: Pos2, r: f32, grande: bool, horario: bool) -> Vec<Pos2> {
    let meio = de.lerp(ate, 0.5);
    let meia = (ate - de).length() / 2.0;
    let r = r.max(meia);
    let altura = (r * r - meia * meia).max(0.0).sqrt();
    let normal = (ate - de).normalized().rot90();
    let lado = if grande == horario { 1.0 } else { -1.0 };
    let centro = meio + normal * altura * lado;
    let a0 = (de - centro).angle();
    let mut volta = (ate - centro).angle() - a0;
    let inteira = std::f32::consts::TAU;
    if horario && volta < 0.0 {
        volta += inteira;
    } else if !horario && volta > 0.0 {
        volta -= inteira;
    }
    let passos = ((volta.abs() / 0.2).ceil() as usize).max(2);
    (1..=passos)
        .map(|i| {
            let a = a0 + volta * i as f32 / passos as f32;
            centro + r * eframe::egui::Vec2::angled(a)
        })
        .collect()
}

fn ler(caminho: &str) -> Vec<Traco> {
    let mut tracos: Vec<Traco> = Vec::new();
    let mut aqui = Pos2::ZERO;
    let mut controle = Pos2::ZERO;
    let comandos: Vec<usize> = caminho
        .char_indices()
        .filter(|(_, c)| c.is_ascii_alphabetic())
        .map(|(i, _)| i)
        .chain([caminho.len()])
        .collect();
    for par in comandos.windows(2) {
        let letra = caminho.as_bytes()[par[0]] as char;
        let n = numeros(&caminho[par[0] + 1..par[1]]);
        let relativo = letra.is_ascii_lowercase();
        let comando = letra.to_ascii_uppercase();
        if comando == 'Z' {
            if let Some(t) = tracos.last_mut() {
                t.fechado = true;
                aqui = t.pontos[0];
            }
            continue;
        }
        let tamanho = match comando {
            'H' | 'V' => 1,
            'C' => 6,
            'S' => 4,
            'A' => 7,
            _ => 2,
        };
        for (vez, v) in n.chunks_exact(tamanho).enumerate() {
            let em = |x: f32, y: f32| {
                if relativo {
                    pos2(aqui.x + x, aqui.y + y)
                } else {
                    pos2(x, y)
                }
            };
            if comando == 'M' && vez == 0 {
                aqui = em(v[0], v[1]);
                tracos.push(Traco {
                    pontos: vec![aqui],
                    fechado: false,
                });
                controle = aqui;
                continue;
            }
            let antes = aqui;
            let mut novos = Vec::new();
            let mut novo_controle = None;
            match comando {
                'H' => novos.push(pos2(if relativo { aqui.x + v[0] } else { v[0] }, aqui.y)),
                'V' => novos.push(pos2(aqui.x, if relativo { aqui.y + v[0] } else { v[0] })),
                'C' | 'S' => {
                    let (c1, resto) = if comando == 'C' {
                        (em(v[0], v[1]), &v[2..])
                    } else {
                        (aqui + (aqui - controle), v)
                    };
                    let (c2, fim) = (em(resto[0], resto[1]), em(resto[2], resto[3]));
                    novos.extend((1..=10).map(|i| {
                        let t = i as f32 / 10.0;
                        let u = 1.0 - t;
                        (antes.to_vec2() * u * u * u
                            + c1.to_vec2() * 3.0 * u * u * t
                            + c2.to_vec2() * 3.0 * u * t * t
                            + fim.to_vec2() * t * t * t)
                            .to_pos2()
                    }));
                    novo_controle = Some(c2);
                }
                'A' => novos.extend(arco(aqui, em(v[5], v[6]), v[0], v[3] != 0.0, v[4] != 0.0)),
                _ => novos.push(em(v[0], v[1])),
            }
            if let Some(ultimo) = novos.last() {
                aqui = *ultimo;
            }
            controle = novo_controle.unwrap_or(aqui);
            // Depois de fechar um traço, o próximo comando começa outro no mesmo lugar.
            if tracos.last().is_none_or(|t| t.fechado) {
                tracos.push(Traco {
                    pontos: vec![antes],
                    fechado: false,
                });
            }
            if let Some(t) = tracos.last_mut() {
                t.pontos.extend(novos);
            }
        }
    }
    tracos
}

/// Divide um polígono simples em triângulos (corte de orelhas). O egui só preenche os convexos.
fn triangulos(pontos: &[Pos2]) -> Vec<[u32; 3]> {
    let cruz = |a: Pos2, b: Pos2, c: Pos2| (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    let area: f32 = (0..pontos.len())
        .map(|i| {
            let (a, b) = (pontos[i], pontos[(i + 1) % pontos.len()]);
            a.x * b.y - b.x * a.y
        })
        .sum();
    let sinal = area.signum();
    let mut resto: Vec<usize> = (0..pontos.len()).collect();
    let mut saida = Vec::new();
    while resto.len() > 3 {
        let n = resto.len();
        let orelha = (0..n).find(|&i| {
            let (a, b, c) = (resto[(i + n - 1) % n], resto[i], resto[(i + 1) % n]);
            let (pa, pb, pc) = (pontos[a], pontos[b], pontos[c]);
            cruz(pa, pb, pc) * sinal >= 0.0
                && !resto.iter().any(|&o| {
                    let p = pontos[o];
                    ![pa, pb, pc].contains(&p)
                        && cruz(pa, pb, p) * sinal > 0.0
                        && cruz(pb, pc, p) * sinal > 0.0
                        && cruz(pc, pa, p) * sinal > 0.0
                })
        });
        let Some(i) = orelha else { break };
        saida.push([resto[(i + n - 1) % n], resto[i], resto[(i + 1) % n]].map(|v| v as u32));
        resto.remove(i);
    }
    if let [a, b, c] = resto[..] {
        saida.push([a, b, c].map(|v| v as u32));
    }
    saida
}

fn pronto(icone: Icone) -> Rc<Vec<Traco>> {
    thread_local! {
        static PRONTOS: RefCell<HashMap<Icone, Rc<Vec<Traco>>>> = RefCell::new(HashMap::new());
    }
    PRONTOS.with(|p| {
        Rc::clone(
            p.borrow_mut()
                .entry(icone)
                .or_insert_with(|| Rc::new(ler(icone.caminho()))),
        )
    })
}

/// Desenha em linha simples, como os ícones do próprio app.
pub fn desenhar(p: &Painter, area: Rect, icone: Icone, cor: Color32) {
    com_estilo(p, area, icone, cor, EstiloDeIcone::Linha);
}

pub fn com_estilo(p: &Painter, area: Rect, icone: Icone, cor: Color32, estilo: EstiloDeIcone) {
    let lado = area.width().min(area.height());
    let origem = Rect::from_center_size(area.center(), eframe::egui::Vec2::splat(lado)).min;
    let escala = lado / 24.0;
    let grossura = escala
        * match estilo {
            EstiloDeIcone::Nenhum => return,
            EstiloDeIcone::Fino => 1.2,
            EstiloDeIcone::Linha | EstiloDeIcone::DoisTons => 1.8,
            EstiloDeIcone::Grosso => 2.8,
            EstiloDeIcone::Cheio => 1.4,
        };
    let preencher = match estilo {
        EstiloDeIcone::Cheio => Some(cor),
        EstiloDeIcone::DoisTons => Some(cor.gamma_multiply(0.25)),
        _ => None,
    };
    let traco = Stroke::new(grossura.max(1.0), cor);
    for t in pronto(icone).iter() {
        let pontos: Vec<Pos2> = t
            .pontos
            .iter()
            .map(|v| origem + v.to_vec2() * escala)
            .collect();
        if let (Some(c), true) = (preencher, t.fechado) {
            let mut malha = Mesh::default();
            for v in &pontos {
                malha.colored_vertex(*v, c);
            }
            for [a, b, c] in triangulos(&pontos) {
                malha.add_triangle(a, b, c);
            }
            p.add(Shape::mesh(malha));
        }
        // Um ponto só (o pingo do "i").
        let pequeno = pontos
            .windows(2)
            .all(|w| w[0].distance(w[1]) < 0.1 * escala);
        if pequeno {
            p.circle_filled(pontos[0], grossura * 0.75, cor);
        } else if t.fechado {
            p.add(Shape::closed_line(pontos, traco));
        } else {
            // Pontas redondas, como nos SVG do desenho.
            for ponta in [pontos.first(), pontos.last()].into_iter().flatten() {
                p.circle_filled(*ponta, grossura / 2.0, cor);
            }
            p.add(Shape::line(pontos, traco));
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn todos_os_caminhos_cabem_na_grade() {
        for icone in Icone::TODOS {
            let tracos = ler(icone.caminho());
            assert!(!tracos.is_empty(), "{icone:?}");
            for t in &tracos {
                for p in &t.pontos {
                    assert!(
                        (-0.5..=24.5).contains(&p.x) && (-0.5..=24.5).contains(&p.y),
                        "{icone:?} sai da grade em {p:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn divide_um_poligono_que_nao_e_convexo() {
        // Um "L": seis pontos dão quatro triângulos com a mesma área do desenho.
        let l =
            [(0., 0.), (2., 0.), (2., 1.), (1., 1.), (1., 3.), (0., 3.)].map(|(x, y)| pos2(x, y));
        let t = triangulos(&l);
        let area: f32 = t
            .iter()
            .map(|[a, b, c]| {
                let (a, b, c) = (l[*a as usize], l[*b as usize], l[*c as usize]);
                ((b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)).abs() / 2.0
            })
            .sum();
        assert_eq!((t.len(), area), (4, 4.0));
    }
}
