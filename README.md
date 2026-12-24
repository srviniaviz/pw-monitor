# PW Monitor

Monitor de sistema detalhado para Windows 10/11 (x64), em Rust com interface nativa (egui).

## Instalar

Baixe o MSI em [Releases](https://github.com/srviniaviz/pw-monitor/releases/latest).

O programa procura versões novas ao abrir e a cada 6 horas. Quando há uma, aparece um botão no menu: ele baixa o MSI, confere o SHA-256 informado pelo GitHub e instala. Nada é instalado sem você clicar.

## Usar a partir do código

    cargo run --release

- `--tab cpu|mem|gpu|io|procs` abre direto em uma tela
- `--pid N` abre os detalhes de um processo
- `--theme claro|escuro` força o tema; sem isso, segue o Windows
- `--check-update` procura uma versão nova, baixa e confere, sem instalar
- `--dump [arquivo]` escreve um relatório em texto, para conferir os números

A temperatura e o consumo da CPU (Ryzen) exigem o driver [PawnIO](https://pawnio.eu) e abrir como administrador. O resto funciona sem admin.

## De onde vem cada dado

| Dado | Fonte |
|---|---|
| Clock por núcleo | PDH: `Processor Frequency` x `% Processor Performance` |
| Temperatura e consumo da CPU | PawnIO, módulo AMDFamily17 (SMN e MSR, só leitura) |
| GPU | NVML (NVIDIA) e contadores `GPU Engine` / `GPU Process Memory` |
| RAM por processo | `NtQuerySystemInformation`, working set privado |
| RAM do kernel | etiquetas de pool; o dono é estimado procurando a etiqueta nos drivers carregados |
| Raio-X de um processo | `QueryWorkingSet` + `VirtualQueryEx`, página por página |

## Limites conhecidos

- "Compartilhada e outros" é calculada por diferença: o Windows não informa os donos sem um driver.
- Temperatura de CPUs Intel e sensores de GPUs AMD/Intel ainda não foram implementados.

`assets/pawnio/AMDFamily17.bin` vem de [namazso/PawnIO.Modules](https://github.com/namazso/PawnIO.Modules) 0.2.12, sob LGPL-2.1 (veja `COPYING` na mesma pasta).

## Desenvolvimento

- `./packaging/build-msi.ps1` compila e gera o instalador em `dist/` (precisa do SDK do .NET)
- Cada push na `main` passa por formatação, clippy, testes e geração do MSI
- Para lançar uma versão: **Actions > Lançar versão > Run workflow**. Ele sobe o número no `Cargo.toml`, cria a tag e publica o MSI em Releases

O instalador ainda não é assinado, então o SmartScreen pode avisar na primeira execução.
