# Code Logins

[Português](#português) · [English](#english)

## Português

Mostra quanto resta do limite de cada conta do Claude e troca de conta com um clique, para quem usa
o Claude Code com mais de uma conta. Fica em um pequeno painel na borda da tela ou em um ícone perto
do relógio. Para Windows 10 e 11.

Projeto independente, sem vínculo com a Anthropic nem aprovação dela.

### O que faz

- Mostra a conta em uso, quanto resta de cada limite e quando ele volta.
- Funciona em português e em inglês. O globo no alto da janela troca o idioma, também no painel e na
  bandeja.
- Troca de conta com um clique. A troca automática, antes de o limite acabar, vem **desligada**; você
  liga nas configurações.
- Guarda o histórico de uso no seu computador, com gráficos.
- Encontra o Claude Code do Windows e o de dentro do WSL, que têm logins separados.

### Antes de instalar: o risco

O aplicativo guarda os seus logins do Claude no seu computador e os renova. A
[página legal da Anthropic](https://code.claude.com/docs/en/legal-and-compliance) diz que
desenvolvedores "may not collect, store, or intermediate Claude.ai credentials or session tokens"
(não podem coletar, guardar nem intermediar credenciais ou tokens de sessão do Claude.ai). Em
fevereiro de 2026 ela também passou a dizer que os tokens dos planos Free, Pro e Max servem só para o
Claude Code e o claude.ai, e a bloquear programas de terceiros que enviam pedidos ao modelo com eles.

Este aplicativo não envia o seu trabalho a lugar nenhum: quem fala com o modelo continua sendo o
próprio Claude Code. A exceção são as contas adicionadas com um token do `claude setup-token`: para
ler o limite delas, cada consulta envia a palavra "hi" ao menor modelo. Se você não quer isso, entre
na conta do jeito normal.

Isto descreve o que o aplicativo faz; não é opinião jurídica. Leia os termos e decida se ele serve
para o seu caso.

### Instalar

Baixe o
[`Code-Logins-windows-x64-setup.exe`](https://github.com/CarllosEduardo07/code-logins/releases/latest/download/Code-Logins-windows-x64-setup.exe)
da [última versão](https://github.com/CarllosEduardo07/code-logins/releases/latest) e abra. Ele
instala só para o seu usuário e não pede senha de administrador.

#### "O Windows protegeu o computador"

Esse aviso aparece porque o instalador **não tem assinatura digital**. Clique em **Mais informações**
e em **Executar assim mesmo**. Antes disso, confira se o arquivo é o que foi publicado, comparando o
resultado com a linha dele em `SHA256SUMS.txt`, na página da versão:

```powershell
Get-FileHash .\Code-Logins-windows-x64-setup.exe -Algorithm SHA256
```

Isso prova que o arquivo é o desta versão, não que a versão é confiável. Para ter certeza, leia o
código e [compile você mesmo](#compilar--building). As atualizações feitas pelo aplicativo são
conferidas com uma chave própria antes de instalar.

### Vindo do CC Logins

1. Feche o CC Logins: clique com o botão direito no ícone dele perto do relógio, ou no painel na
   borda da tela, e escolha **Quit**.
2. Abra o Code Logins. Ele **copia** as contas, as configurações e o histórico, confere cada arquivo
   e só então usa a cópia. Os dados do CC Logins ficam como estavam.
3. Quando as contas aparecerem, desinstale o CC Logins, ou pelo menos desligue a opção dele de
   iniciar com o Windows.

Não volte a usar o CC Logins com as mesmas contas. Cada login só pode ser renovado uma vez: o
aplicativo que renova primeiro desconecta o outro. Por isso os dois nunca abrem juntos: o Code Logins
avisa e fecha se o CC Logins estiver aberto, e o CC Logins não abre enquanto o Code Logins estiver. Se a cópia falhar, nada muda, e ele tenta de novo na próxima vez que abrir.

### Privacidade

- Os tokens são enviados só para `platform.claude.com` (renovar o login) e `api.anthropic.com` (ler o
  uso e saber de quem é a conta). Não há servidor nosso, telemetria nem sincronização.
- O aplicativo também pergunta ao GitHub se existe versão nova, sem enviar nenhum dado seu. Dá para
  desligar em **Configurações → Este computador → Buscar atualizações**.
- Os logins ficam em `%APPDATA%\code-logins\accounts`, criptografados pelo Windows (DPAPI) para o seu
  usuário. O registro de atividades é `%APPDATA%\code-logins\app.log`.
- Para que as conversas abertas continuem depois de uma troca, ele acrescenta uma linha ao
  `settings.json` do Claude Code. A opção **Manter as conversas abertas após uma troca** desliga isso e
  remove a linha. Continuar uma conversa em outra conta mostra o histórico dela a essa conta.

## English

Shows how much is left of each Claude account's limit and switches accounts with one click, for
people who use Claude Code with more than one account. It lives in a small panel on the screen edge or
an icon near the clock. For Windows 10 and 11.

An independent project, not affiliated with or approved by Anthropic.

### What it does

- Shows the account in use, how much of each limit is left and when it resets.
- Works in Portuguese and English. The 文A button at the top of the window changes the language, in the panel
  and the tray too.
- Switches accounts with one click. Switching automatically before a limit runs out is **off** until
  you turn it on in Settings.
- Lets you choose which account comes 1st, 2nd and 3rd, by dragging them into order.
- Keeps your usage history on your computer, with charts.
- Finds Claude Code on Windows and inside WSL, which keep separate logins.

### Before you install: the risk

The app stores your Claude logins on your computer and renews them. Anthropic's
[legal page](https://code.claude.com/docs/en/legal-and-compliance) says developers "may not collect,
store, or intermediate Claude.ai credentials or session tokens". In February 2026 it also began to say
that tokens from Free, Pro and Max plans are for Claude Code and claude.ai only, and to block
third-party programs that send model requests with them.

This app never sends your work anywhere: Claude Code itself still talks to the model. The exception
is accounts added with a token from `claude setup-token`: to read their limit, each check sends the
word "hi" to the smallest model. If you don't want that, sign in to the account normally.

This describes what the app does; it is not a legal opinion. Read the terms and decide whether it fits
your situation.

### Install

Download
[`Code-Logins-windows-x64-setup.exe`](https://github.com/CarllosEduardo07/code-logins/releases/latest/download/Code-Logins-windows-x64-setup.exe)
from the [latest release](https://github.com/CarllosEduardo07/code-logins/releases/latest) and open
it. It installs for your user only and never asks for administrator rights.

#### "Windows protected your PC"

This warning appears because the installer is **not code-signed**. Click **More info**, then **Run
anyway**. First check that the file is the published one, by comparing this with its line in
`SHA256SUMS.txt` on the release page:

```powershell
Get-FileHash .\Code-Logins-windows-x64-setup.exe -Algorithm SHA256
```

That proves the file belongs to this release, not that the release is trustworthy. To be sure, read
the code and [build it yourself](#compilar--building). Updates made by the app are checked against its
own key before they install.

### Moving from CC Logins

1. Close CC Logins: right-click its icon near the clock, or its panel on the screen edge, and choose
   **Quit**.
2. Open Code Logins. It **copies** your accounts, settings and history, checks every file, and only
   then uses the copy. CC Logins' own data stays as it was.
3. Once your accounts show up, uninstall CC Logins, or at least turn off its option to start with
   Windows.

Don't go back to using CC Logins with the same accounts. A login can be renewed only once: whichever
app renews it first signs the other one out. So the two never run together:
Code Logins says so and closes if CC Logins is open, and CC Logins won't open while Code Logins is. If
the copy fails, nothing changes, and it tries again the next time you open it.

### Privacy

- Tokens go only to `platform.claude.com` (renewing a login) and `api.anthropic.com` (reading usage
  and whose account it is). There is no server of ours, no telemetry and no sync.
- The app also asks GitHub whether a newer version exists, sending nothing about you. Turn it off in
  **Settings → This computer → Look for updates**.
- Logins are kept in `%APPDATA%\code-logins\accounts`, encrypted by Windows (DPAPI) for your user. The
  log is `%APPDATA%\code-logins\app.log`.
- So that open chats carry on after a switch, it adds one entry to Claude Code's `settings.json`. The
  option **Keep open chats going after a switch** turns that off and removes the entry. Continuing a
  chat under another account shows that account its history.

If the app can't find Claude Code, set its full path in **Settings → Advanced → Where Claude Code
is**, or in the `CODE_LOGINS_CLAUDE_BIN` environment variable.

## Compilar / Building

Windows, with [Rust](https://rustup.rs/) 1.85+, [Node.js](https://nodejs.org/) 22.22.2+,
[pnpm](https://pnpm.io/) 10.14.0 and the
[MSVC Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/):

```sh
pnpm install
pnpm tauri dev      # run it
pnpm tauri build --config '{"bundle":{"createUpdaterArtifacts":false}}'   # make the installer
```

The code also has macOS and Linux branches, but they are neither released nor tested. See
[CONTRIBUTING.md](CONTRIBUTING.md) before running the tests, and [SECURITY.md](SECURITY.md) to report a vulnerability privately.

## Licença / License

MIT, see [LICENSE](LICENSE) and [NOTICE](NOTICE).
