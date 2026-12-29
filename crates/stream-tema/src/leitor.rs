//! Separa o código em blocos `cabeça { nome: valor; }`, com a linha de cada coisa. Vale para as
//! duas linguagens. Não interpreta nada: quem confere os valores é quem chama.

/// Um problema no código, com a linha (a partir de 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Erro {
    pub linha: usize,
    pub tipo: TipoDeErro,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TipoDeErro {
    /// Código maior que o permitido.
    Grande,
    /// Falta fechar um bloco, um comentário ou aspas.
    FaltaFechar,
    /// Texto fora de um bloco, ou um bloco dentro de outro.
    ForaDoLugar(String),
    ParteDesconhecida(String),
    PropriedadeDesconhecida {
        parte: String,
        nome: String,
    },
    ValorInvalido {
        nome: String,
        aceita: String,
    },
    /// O botão não existe, ou esta ação não existe nesta tela.
    AcaoDesconhecida(String),
    /// Botão protegido: o tema não pode mudá-lo.
    Protegido(String),
    /// Botões demais.
    Demais,
    /// Falta uma propriedade obrigatória.
    Falta(String),
}

pub(crate) struct Declaracao<'a> {
    pub linha: usize,
    pub nome: &'a str,
    pub valor: &'a str,
}

pub(crate) struct Bloco<'a> {
    pub linha: usize,
    pub cabeca: &'a str,
    pub declaracoes: Vec<Declaracao<'a>>,
}

/// Corta o que veio do código antes de mostrar numa mensagem.
pub(crate) fn resumir(texto: &str) -> String {
    texto
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(24)
        .collect()
}

/// Onde o texto começa de verdade, pulando espaços e comentários.
fn pular(codigo: &str, mut i: usize, linha: &mut usize) -> Option<usize> {
    let bytes = codigo.as_bytes();
    loop {
        match bytes.get(i) {
            Some(b'\n') => {
                *linha += 1;
                i += 1;
            }
            Some(b) if b.is_ascii_whitespace() => i += 1,
            Some(b'/') if bytes.get(i + 1) == Some(&b'*') => {
                let fim = codigo[i + 2..].find("*/")?;
                *linha += codigo[i..i + 2 + fim].matches('\n').count();
                i += fim + 4;
            }
            _ => return Some(i),
        }
    }
}

pub(crate) fn blocos<'a>(codigo: &'a str, erros: &mut Vec<Erro>) -> Vec<Bloco<'a>> {
    let mut saida = Vec::new();
    let (mut i, mut linha) = (0, 1);
    let falta = |linha: usize| Erro {
        linha,
        tipo: TipoDeErro::FaltaFechar,
    };
    loop {
        let Some(inicio) = pular(codigo, i, &mut linha) else {
            erros.push(falta(linha));
            return saida;
        };
        if inicio >= codigo.len() {
            return saida;
        }
        let Some(abre) = codigo[inicio..].find(['{', '}']).map(|n| inicio + n) else {
            erros.push(Erro {
                linha,
                tipo: TipoDeErro::ForaDoLugar(resumir(&codigo[inicio..])),
            });
            return saida;
        };
        let linha_da_cabeca = linha;
        linha += codigo[inicio..abre].matches('\n').count();
        if codigo.as_bytes()[abre] == b'}' {
            erros.push(Erro {
                linha,
                tipo: TipoDeErro::ForaDoLugar("}".into()),
            });
            i = abre + 1;
            continue;
        }
        let mut bloco = Bloco {
            linha: linha_da_cabeca,
            cabeca: codigo[inicio..abre].trim(),
            declaracoes: Vec::new(),
        };
        i = abre + 1;
        loop {
            let Some(comeco) = pular(codigo, i, &mut linha) else {
                erros.push(falta(linha));
                return saida;
            };
            match codigo.as_bytes().get(comeco) {
                None => {
                    erros.push(falta(linha));
                    return saida;
                }
                Some(b'}') => {
                    i = comeco + 1;
                    break;
                }
                Some(b';') => {
                    i = comeco + 1;
                    continue;
                }
                _ => {}
            }
            // Até o ponto e vírgula ou o fim do bloco, sem olhar dentro de aspas.
            let mut em_aspas = false;
            let fim = codigo[comeco..].char_indices().find_map(|(n, c)| {
                match c {
                    '"' => em_aspas = !em_aspas,
                    '\n' if em_aspas => return Some(comeco + n),
                    ';' | '}' | '{' if !em_aspas => return Some(comeco + n),
                    _ => {}
                }
                None
            });
            let Some(fim) = fim else {
                erros.push(falta(linha));
                return saida;
            };
            let trecho = &codigo[comeco..fim];
            if codigo.as_bytes()[fim] == b'{' || em_aspas {
                // Bloco dentro de bloco ou aspas abertas: dali em diante nada é confiável.
                erros.push(if em_aspas {
                    falta(linha)
                } else {
                    Erro {
                        linha,
                        tipo: TipoDeErro::ForaDoLugar(resumir(trecho)),
                    }
                });
                return saida;
            }
            let (nome, valor) = trecho.split_once(':').unwrap_or((trecho, ""));
            bloco.declaracoes.push(Declaracao {
                linha,
                nome: nome.trim(),
                valor: valor.trim(),
            });
            linha += trecho.matches('\n').count();
            i = fim;
        }
        saida.push(bloco);
    }
}
