use super::*;
use crate::botoes::{Acao, Botoes};

#[test]
fn prontos_sao_validos_e_o_codigo_vai_e_volta() {
    for pronto in Pronto::TODOS {
        let folha = pronto.folha();
        let codigo = folha.escrever();
        let (lida, erros) = Folha::default().ler_por_cima(&codigo);
        assert_eq!(erros, [], "{pronto:?}");
        assert_eq!(lida, folha, "{pronto:?}");
        for tela in Tela::TODAS {
            assert_eq!(
                pouco_contraste(&folha.estilos(Some(tela))),
                [],
                "{pronto:?}"
            );
        }
    }
}

#[test]
fn uma_tela_muda_sem_mexer_nas_outras() {
    let (folha, erros) = Pronto::Escuro.folha().ler_por_cima(
        "/* só a tela\n de assistir */ watch button { background: #ff8800; border-radius: 20 }",
    );
    assert_eq!(erros, []);
    let cor = |tela| folha.estilos(Some(tela)).button.1.fundo.pintura;
    assert_eq!(cor(Tela::Watch), Pintura::Cor(Cor::rgb(255, 136, 0)));
    assert_eq!(cor(Tela::Start), Pintura::Cor(Cor::rgb(0x34, 0x34, 0x37)));
}

#[test]
fn erros_dizem_a_linha_e_o_resto_vale() {
    let codigo = "window {\n  background: url(http://x/y.png);\n  color: red;\n}\nbody { }\n\
                  text {\n  font-size: 900px;\n  color: #fff;\n}\ntitlebar { background: red; }\n\
                  button {";
    let (folha, erros) = Folha::default().ler_por_cima(codigo);
    let linhas: Vec<usize> = erros.iter().map(|e| e.linha).collect();
    assert_eq!(linhas, [2, 3, 5, 7, 10, 11]);
    assert_eq!(folha.valor(None, Parte::Text, "color"), Some("#ffffff"));
    assert_eq!(folha.valor(None, Parte::Window, "background"), None);
}

#[test]
fn nada_perigoso_passa() {
    for valor in [
        "url(file:///etc/passwd)",
        "url(imagem.png)",
        "url( imagem )",
        "expression(alert(1))",
        "javascript:alert(1)",
        "linear-gradient(1e9deg, #000, #fff)",
        "linear-gradient(NaNdeg, #000, #fff)",
        "linear-gradient(#000)",
        "linear-gradient(#000, url(imagem))",
        "var(--x)",
        "#12345",
        "#ééé",
        "",
    ] {
        let mut folha = Folha::default();
        assert!(
            !folha.definir(Seletor::geral(Parte::Window), "background", valor),
            "{valor}"
        );
    }
    let mut folha = Folha::default();
    for (parte, nome, valor) in [
        (Parte::Text, "font-family", "../../etc/x"),
        (Parte::Text, "font-size", "inf"),
        (Parte::Text, "font-size", "-5px"),
        (Parte::Button, "box-shadow", "0 0 9999px red"),
        (Parte::Button, "display", "none"),
        (Parte::Titlebar, "background", "red"),
        (Parte::Home, "order", "broadcast broadcast watch"),
    ] {
        assert!(
            !folha.definir(Seletor::geral(parte), nome, valor),
            "{valor}"
        );
    }
    assert_eq!(folha, Folha::default());
}

#[test]
fn botoes_criam_mudam_e_respeitam_os_protegidos() {
    let codigo = "change copy-invite { text: \"Convite; já {\"; icon: estrela; order: 1; }\n\
                  create cheia { action: fullscreen; text: \"Tela toda\"; place: right; }\n\
                  change end { hidden: yes; }\n\
                  change open-stream { hidden: yes; }\n\
                  create x { action: accept; }\n\
                  create y { action: end; text: \"Copiar\"; }\n\
                  create z { text: \"sem ação\"; }\n\
                  change draw { onclick: run(); }\n\
                  change organize { hidden: yes; }";
    let (botoes, erros) = Botoes::ler(codigo);
    let linhas: Vec<usize> = erros.iter().map(|e| e.linha).collect();
    assert_eq!(linhas, [3, 4, 5, 6, 7, 8]);
    assert_eq!(botoes.criados.len(), 1);
    assert_eq!(
        botoes.mudado(Acao::CopiarConvite).unwrap().texto.as_deref(),
        Some("Convite; já {")
    );
    assert!(botoes.mudado(Acao::Organizar).unwrap().escondido);
    assert!(botoes.mudado(Acao::Encerrar).is_none());
    assert_eq!(Botoes::ler(&botoes.escrever()), (botoes, vec![]));
}

#[test]
fn texto_que_engana_nao_entra() {
    for texto in ["\u{202e}raicnerE", "a\u{200b}b", "a\nb", ""] {
        let (botoes, erros) = Botoes::ler(&format!("change draw {{ text: \"{texto}\"; }}"));
        assert!(!erros.is_empty(), "{texto:?}");
        assert_eq!(botoes, Botoes::default());
    }
}

#[test]
fn limites_de_tamanho_e_quantidade() {
    let grande = "window { }\n".repeat(MAXIMO_DO_CODIGO / 8);
    let (_, erros) = Folha::default().ler_por_cima(&grande);
    assert_eq!(erros[0].tipo, TipoDeErro::Grande);
    let muitos: String = (0..200)
        .map(|i| format!("create b{i} {{ action: draw; }}\n"))
        .collect();
    let (botoes, erros) = Botoes::ler(&muitos);
    assert_eq!(botoes.criados.len(), botoes::MAXIMO_DE_CRIADOS);
    assert_eq!(erros[0].tipo, TipoDeErro::Demais);
    let ruins = "nada { }\n".repeat(5000);
    assert!(Folha::default().ler_por_cima(&ruins).1.len() <= MAXIMO_DE_ERROS + 1);
}

/// Sorteio simples e repetível (xorshift), para não depender de outro crate.
struct Sorteio(u64);

impl Sorteio {
    fn ate(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }
}

/// Lixo, pedaços de código e código bom estragado: o leitor nunca quebra, e o que sai dele é
/// sempre um tema que ele mesmo aceita de volta.
#[test]
fn entradas_aleatorias_nunca_quebram() {
    const PEDACOS: [&str; 40] = [
        "{",
        "}",
        ";",
        ":",
        "\"",
        "/*",
        "*/",
        "\n",
        " ",
        "(",
        ")",
        ",",
        "#",
        "#fff",
        "px",
        "%",
        "window",
        "watch",
        "button",
        "home",
        "background",
        "font-size",
        "color",
        "box-shadow",
        "linear-gradient(",
        "url(imagem)",
        "dots(",
        "99999999999",
        "-",
        "inset",
        "create",
        "change",
        "action",
        "text",
        "é",
        "漢",
        "\u{202e}",
        "\0",
        "deg",
        "😀",
    ];
    let mut s = Sorteio(0x9E37_79B9_7F4A_7C15);
    let bom = format!(
        "{}\nchange draw {{ text: \"a\"; }}",
        Pronto::Neon.folha().escrever()
    );
    for volta in 0..20_000 {
        let codigo: String = if volta % 2 == 0 {
            (0..s.ate(40)).map(|_| PEDACOS[s.ate(40)]).collect()
        } else {
            let mut letras: Vec<char> = bom.chars().collect();
            for _ in 0..1 + s.ate(8) {
                if letras.is_empty() {
                    break;
                }
                let i = s.ate(letras.len());
                match s.ate(3) {
                    0 => {
                        letras.remove(i);
                    }
                    1 => letras.truncate(i.max(1)),
                    _ => letras
                        .splice(i..i, PEDACOS[s.ate(40)].chars())
                        .for_each(drop),
                }
            }
            letras.into_iter().collect()
        };
        let (folha, erros) = Folha::default().ler_por_cima(&codigo);
        let linhas = codigo.matches('\n').count() + 1;
        assert!(erros.iter().all(|e| (1..=linhas).contains(&e.linha)));
        assert_eq!(
            Folha::default().ler_por_cima(&folha.escrever()),
            (folha.clone(), vec![])
        );
        if volta % 20 == 0 {
            let _ = pouco_contraste(&folha.estilos(Some(Tela::Watch)));
        }
        let (botoes, _) = Botoes::ler(&codigo);
        assert!(botoes.mudados.iter().all(|b| !b.acao.protegida()));
        assert_eq!(Botoes::ler(&botoes.escrever()), (botoes, vec![]));
    }
}

#[test]
fn exemplos_do_leia_me_funcionam() {
    let leia_me = include_str!("../../../README.md").replace("\r\n", "\n");
    let bloco = |inicio: &str| {
        let resto = leia_me.split_once(inicio).expect("bloco no README").1;
        resto.split_once("```").expect("fim do bloco").0.to_string()
    };
    let (_, erros) = Folha::default().ler_por_cima(&bloco("```css\n"));
    assert_eq!(erros, []);
    let (_, erros) = Botoes::ler(&bloco("```text\n/* botões */"));
    assert_eq!(erros, []);
}
