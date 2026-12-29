//! A folha traduzida em valores prontos para desenhar.

use crate::folha::{Folha, Parte, Tela};
use crate::valores::{Cor, numero};

macro_rules! opcoes {
    ($(#[$m:meta])* $nome:ident { $($(#[$v:meta])* $variante:ident = $texto:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $nome { $($(#[$v])* $variante),+ }

        impl $nome {
            pub const TODOS: &'static [$nome] = &[$($nome::$variante),+];

            /// Nome no código.
            pub const fn nome(self) -> &'static str {
                match self { $($nome::$variante => $texto),+ }
            }

            pub fn ler(texto: &str) -> Option<Self> {
                Self::TODOS.iter().copied().find(|v| v.nome() == texto)
            }
        }
    };
}

opcoes!(TipoDeBorda { Nenhuma = "none", Lisa = "solid", Tracejada = "dashed", Pontilhada = "dotted", Dupla = "double" });
opcoes!(Lado { Esquerda = "left", Direita = "right", Topo = "top", Baixo = "bottom" });
opcoes!(LetrasEm { Normal = "none", Maiusculas = "uppercase", Minusculas = "lowercase" });
opcoes!(TamanhoDaImagem { Cobrir = "cover", Caber = "contain", Repetir = "repeat" });
opcoes!(EstiloDeIcone { Nenhum = "none", Fino = "thin", Linha = "line", Grosso = "bold", Cheio = "filled", DoisTons = "duotone" });
opcoes!(PosicaoDoIcone { Antes = "left", Depois = "right", EmCima = "top" });
opcoes!(Posicionar { Coluna = "column", Linha = "row", Grade = "grid" });
opcoes!(Alinhar { Comeco = "start", Meio = "center", Fim = "end" });
opcoes!(OndeIcone { Botoes = "button", Coluna = "sidebar", Titulos = "heading", Barra = "titlebar" });

/// Ícones que o tema pode escolher (desenhados pelo app).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Glifo {
    Tv,
    Antena,
    Play,
    Olho,
    Engrenagem,
    Ajustes,
    Raio,
    Casa,
    Pessoa,
    Estrela,
    Coracao,
    Fone,
}

impl Glifo {
    pub const TODOS: [Glifo; 12] = [
        Glifo::Tv,
        Glifo::Antena,
        Glifo::Play,
        Glifo::Olho,
        Glifo::Engrenagem,
        Glifo::Ajustes,
        Glifo::Raio,
        Glifo::Casa,
        Glifo::Pessoa,
        Glifo::Estrela,
        Glifo::Coracao,
        Glifo::Fone,
    ];

    pub const fn nome(self) -> &'static str {
        match self {
            Glifo::Tv => "tv",
            Glifo::Antena => "antena",
            Glifo::Play => "play",
            Glifo::Olho => "olho",
            Glifo::Engrenagem => "engrenagem",
            Glifo::Ajustes => "ajustes",
            Glifo::Raio => "raio",
            Glifo::Casa => "casa",
            Glifo::Pessoa => "pessoa",
            Glifo::Estrela => "estrela",
            Glifo::Coracao => "coracao",
            Glifo::Fone => "fone",
        }
    }

    pub fn ler(texto: &str) -> Option<Self> {
        Self::TODOS.into_iter().find(|g| g.nome() == texto)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fonte {
    pub familia: String,
    pub tamanho: f32,
    /// 300 a 800.
    pub peso: u16,
    pub italico: bool,
    pub cor: Cor,
    pub espaco: f32,
    pub letras: LetrasEm,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sombra {
    pub interna: bool,
    pub x: f32,
    pub y: f32,
    pub desfoque: f32,
    pub espalhar: f32,
    pub cor: Cor,
}

/// Separa por vírgulas que não estão dentro de parênteses.
fn separar(texto: &str) -> Vec<&str> {
    let (mut nivel, mut inicio, mut partes) = (0_i32, 0, Vec::new());
    for (i, c) in texto.char_indices() {
        match c {
            '(' => nivel += 1,
            ')' => nivel -= 1,
            ',' if nivel == 0 => {
                partes.push(texto[inicio..i].trim());
                inicio = i + 1;
            }
            _ => {}
        }
    }
    partes.push(texto[inicio..].trim());
    partes
}

impl Sombra {
    /// `none`, ou até três sombras: `[inset] x y desfoque [espalhar] cor`.
    pub fn ler_lista(texto: &str) -> Option<Vec<Self>> {
        if texto == "none" {
            return Some(Vec::new());
        }
        let partes = separar(texto);
        if partes.len() > 3 {
            return None;
        }
        partes.into_iter().map(Self::ler).collect()
    }

    fn ler(texto: &str) -> Option<Self> {
        let mut palavras: Vec<&str> = texto.split_whitespace().collect();
        let interna = palavras.first() == Some(&"inset");
        if interna {
            palavras.remove(0);
        }
        let cor = Cor::ler(palavras.pop()?)?;
        if !(2..=4).contains(&palavras.len()) {
            return None;
        }
        let medidas = palavras
            .into_iter()
            .map(|p| numero(p, "px").filter(|v| (-60.0..=60.0).contains(v)))
            .collect::<Option<Vec<f32>>>()?;
        let desfoque = medidas.get(2).copied().unwrap_or(0.0);
        (desfoque >= 0.0).then_some(Self {
            interna,
            x: medidas[0],
            y: medidas[1],
            desfoque,
            espalhar: medidas.get(3).copied().unwrap_or(0.0),
            cor,
        })
    }

    pub fn escrever_lista(lista: &[Self]) -> String {
        if lista.is_empty() {
            return "none".into();
        }
        lista
            .iter()
            .map(|s| {
                format!(
                    "{}{}px {}px {}px {}px {}",
                    if s.interna { "inset " } else { "" },
                    s.x,
                    s.y,
                    s.desfoque,
                    s.espalhar,
                    s.cor.escrever()
                )
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Borda {
    pub tipo: TipoDeBorda,
    pub espessura: f32,
    pub cor: Cor,
    pub raio: f32,
    pub sombras: Vec<Sombra>,
}

impl Borda {
    /// Espessura que aparece (0 sem borda).
    pub fn visivel(&self) -> f32 {
        if self.tipo == TipoDeBorda::Nenhuma {
            0.0
        } else {
            self.espessura
        }
    }
}

/// Com o que um fundo é pintado.
#[derive(Debug, Clone, PartialEq)]
pub enum Pintura {
    Cor(Cor),
    /// Graus como no CSS: 0 sobe, 90 vai para a direita.
    Linear {
        graus: f32,
        cores: Vec<Cor>,
    },
    Radial(Vec<Cor>),
    Pontos(Cor, Cor),
    Grade(Cor, Cor),
    Listras(Cor, Cor),
    /// A imagem que a pessoa escolheu para o tema. O código nunca diz qual arquivo é.
    Imagem,
}

impl Pintura {
    pub fn ler(texto: &str) -> Option<Self> {
        let texto = texto.trim();
        if texto == "url(imagem)" {
            return Some(Pintura::Imagem);
        }
        let Some((nome, resto)) = texto.split_once('(') else {
            return Cor::ler(texto).map(Pintura::Cor);
        };
        let mut partes = separar(resto.strip_suffix(')')?);
        let cores = |partes: &[&str]| -> Option<Vec<Cor>> {
            (2..=6)
                .contains(&partes.len())
                .then(|| partes.iter().map(|p| Cor::ler(p)).collect::<Option<_>>())?
        };
        let duas = |partes: &[&str]| match partes {
            [a, b] => Some((Cor::ler(a)?, Cor::ler(b)?)),
            _ => None,
        };
        match nome.trim() {
            "linear-gradient" => {
                let graus = match partes.first()?.strip_suffix("deg") {
                    Some(g) => {
                        let g = numero(g, "").filter(|g| (-360.0..=360.0).contains(g))?;
                        partes.remove(0);
                        g.rem_euclid(360.0)
                    }
                    None => 180.0,
                };
                Some(Pintura::Linear {
                    graus,
                    cores: cores(&partes)?,
                })
            }
            "radial-gradient" => {
                if partes.first() == Some(&"circle") {
                    partes.remove(0);
                }
                Some(Pintura::Radial(cores(&partes)?))
            }
            "dots" => duas(&partes).map(|(a, b)| Pintura::Pontos(a, b)),
            "grid" => duas(&partes).map(|(a, b)| Pintura::Grade(a, b)),
            "stripes" => duas(&partes).map(|(a, b)| Pintura::Listras(a, b)),
            _ => None,
        }
    }

    pub fn escrever(&self) -> String {
        let lista = |cores: &[Cor]| {
            cores
                .iter()
                .map(|c| c.escrever())
                .collect::<Vec<_>>()
                .join(", ")
        };
        match self {
            Pintura::Cor(c) => c.escrever(),
            Pintura::Linear { graus, cores } => {
                format!("linear-gradient({graus}deg, {})", lista(cores))
            }
            Pintura::Radial(cores) => format!("radial-gradient(circle, {})", lista(cores)),
            Pintura::Pontos(a, b) => format!("dots({})", lista(&[*a, *b])),
            Pintura::Grade(a, b) => format!("grid({})", lista(&[*a, *b])),
            Pintura::Listras(a, b) => format!("stripes({})", lista(&[*a, *b])),
            Pintura::Imagem => "url(imagem)".into(),
        }
    }

    /// Cores usadas (nenhuma, na imagem).
    pub fn cores(&self) -> Vec<Cor> {
        match self {
            Pintura::Cor(c) => vec![*c],
            Pintura::Linear { cores, .. } | Pintura::Radial(cores) => cores.clone(),
            Pintura::Pontos(a, b) | Pintura::Grade(a, b) | Pintura::Listras(a, b) => vec![*a, *b],
            Pintura::Imagem => Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fundo {
    pub pintura: Pintura,
    pub tamanho: TamanhoDaImagem,
    /// Desfoque da imagem, em pontos.
    pub desfoque: f32,
    /// Escurecer: 0 a 0,9.
    pub escurecer: f32,
    /// 0 a 1.
    pub opacidade: f32,
}

impl Fundo {
    /// Cores opacas que podem ficar atrás de um texto, já escurecidas. Transparentes não contam.
    pub fn cores(&self) -> Vec<Cor> {
        if self.opacidade < 0.5 {
            return Vec::new();
        }
        self.pintura
            .cores()
            .into_iter()
            .filter(|c| c.0[3] >= 128)
            .map(|c| Cor([c.0[0], c.0[1], c.0[2], 255]).misturar(Cor::rgb(0, 0, 0), self.escurecer))
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Caixa {
    pub fundo: Fundo,
    pub borda: Borda,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Icones {
    pub estilo: EstiloDeIcone,
    pub tamanho: f32,
    pub cor: Cor,
    pub posicao: PosicaoDoIcone,
    pub onde: Vec<OndeIcone>,
    pub transmitir: Glifo,
    pub assistir: Glifo,
    pub configuracoes: Glifo,
}

impl Icones {
    pub fn aparece(&self, onde: OndeIcone) -> bool {
        self.estilo != EstiloDeIcone::Nenhum && self.onde.contains(&onde)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Inicio {
    pub posicionar: Posicionar,
    pub alinhar: Alinhar,
    pub ajustar: Alinhar,
    pub espaco: f32,
    /// Ordem dos três botões, pelo nome no código (`broadcast`, `watch`, `settings`).
    pub ordem: [Tela; 3],
}

/// Tudo o que uma tela precisa para se desenhar.
#[derive(Debug, Clone, PartialEq)]
pub struct Estilos {
    pub window: Caixa,
    pub titlebar: Fonte,
    pub sidebar: (Fonte, Caixa),
    pub lado_da_coluna: Lado,
    pub largura_da_coluna: f32,
    pub panel: Caixa,
    pub video: Borda,
    pub heading: Fonte,
    pub text: Fonte,
    pub button: (Fonte, Caixa),
    pub icon: Icones,
    pub home: Inicio,
}

/// Lê valores de uma parte; o que faltar vem do tema escuro.
struct Origem<'a> {
    folha: &'a Folha,
    padrao: &'a Folha,
    tela: Option<Tela>,
    parte: Parte,
}

impl Origem<'_> {
    fn texto(&self, nome: &str) -> &str {
        self.folha
            .valor(self.tela, self.parte, nome)
            .or_else(|| self.padrao.valor(None, self.parte, nome))
            .unwrap_or_default()
    }

    fn px(&self, nome: &str) -> f32 {
        numero(self.texto(nome), "px").unwrap_or_default()
    }

    fn fracao(&self, nome: &str) -> f32 {
        numero(self.texto(nome), "%").unwrap_or_default() / 100.0
    }

    fn cor(&self, nome: &str) -> Cor {
        Cor::ler(self.texto(nome)).unwrap_or(Cor::TRANSPARENTE)
    }

    fn fonte(&self) -> Fonte {
        Fonte {
            familia: self.texto("font-family").into(),
            tamanho: self.px("font-size"),
            peso: self.texto("font-weight").parse().unwrap_or(400),
            italico: self.texto("font-style") == "italic",
            cor: self.cor("color"),
            espaco: self.px("letter-spacing"),
            letras: LetrasEm::ler(self.texto("text-transform")).unwrap_or(LetrasEm::Normal),
        }
    }

    fn borda(&self) -> Borda {
        Borda {
            tipo: TipoDeBorda::ler(self.texto("border-style")).unwrap_or(TipoDeBorda::Nenhuma),
            espessura: self.px("border-width"),
            cor: self.cor("border-color"),
            raio: self.px("border-radius"),
            sombras: Sombra::ler_lista(self.texto("box-shadow")).unwrap_or_default(),
        }
    }

    fn caixa(&self) -> Caixa {
        Caixa {
            fundo: Fundo {
                pintura: Pintura::ler(self.texto("background"))
                    .unwrap_or(Pintura::Cor(Cor::TRANSPARENTE)),
                tamanho: TamanhoDaImagem::ler(self.texto("background-size"))
                    .unwrap_or(TamanhoDaImagem::Cobrir),
                desfoque: self.px("background-blur"),
                escurecer: self.fracao("background-dim"),
                opacidade: self.fracao("background-opacity"),
            },
            borda: self.borda(),
        }
    }
}

impl Folha {
    /// Os valores de uma tela (`None`: os gerais).
    pub fn estilos(&self, tela: Option<Tela>) -> Estilos {
        let padrao = crate::Pronto::Escuro.folha();
        let de = |parte| Origem {
            folha: self,
            padrao: &padrao,
            tela,
            parte,
        };
        let coluna = de(Parte::Sidebar);
        let icone = de(Parte::Icon);
        let inicio = de(Parte::Home);
        let glifo = |nome, reserva| Glifo::ler(icone.texto(nome)).unwrap_or(reserva);
        let alinhar = |nome| Alinhar::ler(inicio.texto(nome)).unwrap_or(Alinhar::Meio);
        let mut ordem = [Tela::Broadcast, Tela::Watch, Tela::Settings];
        for (lugar, nome) in ordem
            .iter_mut()
            .zip(inicio.texto("order").split_whitespace())
        {
            *lugar = Tela::ler(nome).unwrap_or(*lugar);
        }
        Estilos {
            window: de(Parte::Window).caixa(),
            titlebar: de(Parte::Titlebar).fonte(),
            sidebar: (coluna.fonte(), coluna.caixa()),
            lado_da_coluna: Lado::ler(coluna.texto("position")).unwrap_or(Lado::Esquerda),
            largura_da_coluna: coluna.px("width"),
            panel: de(Parte::Panel).caixa(),
            video: de(Parte::Video).borda(),
            heading: de(Parte::Heading).fonte(),
            text: de(Parte::Text).fonte(),
            button: (de(Parte::Button).fonte(), de(Parte::Button).caixa()),
            icon: Icones {
                estilo: EstiloDeIcone::ler(icone.texto("style")).unwrap_or(EstiloDeIcone::Nenhum),
                tamanho: icone.px("size"),
                cor: icone.cor("color"),
                posicao: PosicaoDoIcone::ler(icone.texto("position"))
                    .unwrap_or(PosicaoDoIcone::Antes),
                onde: icone
                    .texto("show")
                    .split_whitespace()
                    .filter_map(OndeIcone::ler)
                    .collect(),
                transmitir: glifo("broadcast", Glifo::Tv),
                assistir: glifo("watch", Glifo::Play),
                configuracoes: glifo("settings", Glifo::Engrenagem),
            },
            home: Inicio {
                posicionar: Posicionar::ler(inicio.texto("layout")).unwrap_or(Posicionar::Coluna),
                alinhar: alinhar("align"),
                ajustar: alinhar("justify"),
                espaco: inicio.px("gap"),
                ordem,
            },
        }
    }
}
