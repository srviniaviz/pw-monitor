# Prompt para o Claude Design

Copie tudo abaixo da linha. Se puder, anexe também capturas das telas atuais.

---

Redesenhe a interface do **PW Monitor**, um monitor de sistema para Windows 11 feito para quem acha o Gerenciador de Tarefas raso. Quem usa é uma pessoa técnica, que joga e programa no mesmo PC, e abre o app para responder três perguntas:

1. O que está comendo a minha RAM?
2. A que clock e temperatura a CPU e a GPU estão agora?
3. Qual programa está deixando o PC lento?

A resposta precisa aparecer em até dois segundos de olhada. O app fica aberto o dia todo no segundo monitor, então tem que ser bonito parado e legível de longe.

## O que quero de você

- Proponha **três direções visuais bem diferentes entre si** para a tela de CPU. Dê um nome e uma frase de conceito a cada uma. Depois da minha escolha, aplique a escolhida às cinco telas.
- Tenha uma ideia visual própria, tirada do assunto: silício, clock, calor, ocupação de memória. Evite a cara de "dashboard genérico": grade de cartões iguais, neon em fundo preto, gradiente roxo, brilho em tudo.
- Tema escuro como principal. Entregue também o tema claro da direção escolhida.
- Textos em português do Brasil, com vírgula decimal (4,53 GHz).

## Telas e dados reais

Use estes valores, que são do meu PC. Não invente métricas novas.

**Navegação lateral**, sempre visível, com valor ao vivo e minigráfico em cada item: CPU (21%, 4,38 GHz, temperatura), Memória (25,9 de 31,9 GB), GPU (4%, 45 °C), Disco e rede (1,0 MB/s), Processos (375). No rodapé: intervalo de atualização (0,5 s, 1 s, 2 s) e "Reabrir como admin".

**CPU**: AMD Ryzen 7 5700X, 8 núcleos, 16 threads, base 3,40 GHz.
- Destaque: temperatura, consumo em watts, uso total e clock médio.
- Os 8 núcleos, cada um com clock (4,53 / 4,50 / 4,35 / 4,33 / 4,30 / 4,30 / 4,58 / 4,49 GHz), histórico do clock e o uso das suas 2 threads. É a parte mais importante da tela.
- Históricos de 3 minutos: uso, clock, temperatura e consumo.
- Secundário: tempo no kernel, interrupções, trocas de contexto, caches L1/L2/L3, tempo ligado.
- O layout precisa aguentar de 4 a 32 núcleos, inclusive CPUs com núcleos P e E.

**Memória**: 25,9 GB em uso de 31,9 GB.
- Composição do total: programas 15,7 GB, comprimida 1,2 GB, kernel e drivers 2,8 GB, cache ativo 720 MB, compartilhada e outros 5,6 GB, modificada 82 MB, em cache 5,9 GB, livre 47 MB. Deixe claro que "em cache" conta como disponível.
- Quem está usando: chrome.exe (33 processos) 4,28 GB, vmmemWSL 3,01 GB, claude.exe (17) 1,37 GB, Memory Compression 1,21 GB, node.exe (9) 1,00 GB, Discord.exe (6) 622 MB.
- Dentro do kernel: buffers de rastreamento ETW 544 MB, cache de nomes de arquivos 183 MB, buffers de DMA 129 MB, nvlddmkm.sys 69 MB.
- Pentes: 2 x 16 GB DDR4 a 2933 MT/s, com aviso de que o modelo é de 3200 e o XMP pode estar desligado.

**GPU**: NVIDIA GeForce RTX 5060.
- Destaque: 45 °C, uso 4%, núcleo 1702 de 3090 MHz, memória 7001 de 14001 MHz, 23,8 de 145 W, VRAM 1,97 de 7,96 GB.
- Secundário: ventoinhas (paradas), PCIe 3.0 x8, estado P3, motivo de limitação do clock, codificação e decodificação de vídeo.
- Históricos: uso, temperatura, clocks, consumo, VRAM. Lista de VRAM por programa.

**Disco e rede**: por dispositivo, tempo ativo, leitura, escrita, latência, download e upload, com histórico.

**Processos**: tabela densa e ordenável com nome, PID, CPU, RAM, RAM total, commit, GPU, VRAM, E/S, threads e handles. Tem busca e agrupamento por programa (linha que expande). Ao selecionar um processo, abre um painel lateral com detalhes, "Finalizar", "Abrir local" e "Analisar memória", que mostra quanto é heap, pilha, DLL e arquivo mapeado.

Mostre também estes estados: carregando, sensor indisponível ("abra como admin"), busca sem resultado, confirmação para finalizar processo e alerta de temperatura alta.

## Limites técnicos

O app é nativo, em Rust com egui. Não é uma página web. O design precisa poder ser refeito com:

- Retângulos (com cantos arredondados), linhas, círculos, polígonos, malhas com gradiente simples e texto.
- Sem blur, vidro fosco, blend modes, máscaras complexas ou 3D.
- Animações curtas e simples. Os dados mudam 1 vez por segundo e o monitor não pode gastar CPU se enfeitando.
- No máximo duas famílias de fonte, com licença livre ou já presentes no Windows. Números com largura fixa, para não tremerem ao atualizar.
- Janela de 940x560 até 2560x1440. Desenhe em 1240x800.

## Regras de leitura

- Cor sempre com função: identidade, intensidade ou alerta. Reserve amarelo e vermelho para alertas e acompanhe-os de texto ou ícone.
- As cores precisam ser distinguíveis por daltônicos e o texto precisa de contraste mínimo de 4,5:1.
- Nunca dois eixos verticais no mesmo gráfico.
- Todo gráfico tem escala visível e mostra o valor exato ao passar o mouse.

## Entrega

Junto com as telas da direção escolhida, entregue uma folha de especificação: cores em hex com a função de cada uma nos dois temas, tamanhos e pesos de fonte, espaçamentos, raios, espessuras de linha e os estados normal, hover, selecionado e desabilitado de cada componente.
