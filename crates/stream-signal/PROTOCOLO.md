# Protocolo do servidor de encontro do Stream

O servidor de encontro (`stream-signal`) só junta pessoas numa **sala** e repassa mensagens.
Ele nunca vê o vídeo, os endereços de rede nem quem é quem: tudo o que passa por ele já vai
cifrado pelo app com a chave do código de convite. Com esta descrição dá para escrever um
servidor próprio em qualquer linguagem.

## Conexão

- WebSocket (RFC 6455), mensagens de **texto** com um objeto **JSON** cada.
- Endereço: `ws://host:porta` (porta padrão 47900) ou `wss://host` atrás de um proxy com TLS.
- O caminho (`/`) é ignorado. Não há login: quem sabe a sala, entra.
- O app manda pings do WebSocket a cada 20 s; responda com pong (as bibliotecas fazem isso).

## Mensagens do app para o servidor

| JSON | O que faz |
| --- | --- |
| `{"tipo":"entrar","sala":"<hex>"}` | Entra na sala (sai da anterior, se houver). A sala tem de 16 a 128 caracteres hexadecimais; o app usa 64 (um SHA-256). Responde `ok` ou `erro`. |
| `{"tipo":"enviar","dados":"<base64>"}` | Repassa `dados` a **todos os outros** da mesma sala (não a quem enviou). Não responde nada se deu certo. |
| `{"tipo":"sair"}` | Sai da sala. Responde `ok`. Fechar a conexão também tira da sala. |

## Mensagens do servidor para o app

| JSON | Quando |
| --- | --- |
| `{"tipo":"ok"}` | Entrou (ou saiu) da sala. |
| `{"tipo":"mensagem","dados":"<base64>"}` | Alguém da sala enviou `dados` (repassado sem mexer). |
| `{"tipo":"erro","motivo":"<texto>"}` | Pedido recusado (sala inválida, cheia, mensagens demais...). |

O app ignora campos que não conhece, então um servidor pode mandar campos a mais.

## Regras do servidor de referência

- Nada é guardado: quem entra depois não recebe mensagens antigas, e a sala some quando o
  último sai. (O app repete os pedidos de tempos em tempos, então mensagens perdidas não
  travam nada.)
- Limites: 8 pessoas por sala, 64 kB por mensagem, 60 mensagens a cada 10 s por conexão,
  2000 conexões e 20 000 salas; conexão sem sinal por 2 minutos é fechada, e a entrada (o
  aperto de mão do WebSocket) tem 10 segundos ao todo.
- 32 conexões ao mesmo tempo por endereço da internet (no IPv6, por faixa /64). Mude com
  `--por-endereco N`; 0 tira o limite. Endereços da rede local não contam, porque atrás de um
  proxy todos chegam por ele: nesse caso, ponha o limite por pessoa no proxy.
- Não registra endereços IP nem conteúdo. A contagem por endereço fica só na memória e some
  quando a conexão fecha.

## O que vai dentro de `dados` (feito pelo app, não pelo servidor)

Para quem quiser entender a segurança, não é preciso para escrever o servidor:

1. O convite tem 32 letras e números: um segredo e um resumo da identidade de quem transmite. Ele
   passa pelo Argon2id; disso sai a sala (`SHA-256`) e a chave da sala (HKDF). O resumo
   nunca vai para o servidor, e o app só aceita respostas da identidade que combina com ele.
2. Cada mensagem é um JSON assinado com a identidade Ed25519 da pessoa e cifrado com
   XChaCha20-Poly1305 usando a chave da sala.
3. A oferta e a resposta da sessão WebRTC (com endereços e a impressão do certificado DTLS)
   vão cifradas mais uma vez, com uma chave X25519 só daquele par de pessoas.

Por isso o servidor não consegue ler, trocar nem inventar mensagens: o app descarta tudo o
que não abre com a chave da sala ou não tem assinatura válida.

## Hospedar

```sh
cargo run --release -p stream-signal -- --porta 47900
```

Ou com Docker (veja o `Dockerfile` nesta pasta; o servidor roda sem administrador no contêiner). Para `wss://`, coloque um proxy com TLS na
frente (Caddy faz isso sozinho: `reverse_proxy localhost:47900`). Abra a porta TCP no
firewall/roteador se for receber conexões de fora.
