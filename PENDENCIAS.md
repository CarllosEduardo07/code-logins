# Pendências do Code Logins

Atualizado em 27/12/2026. A versão 1.1.0 está publicada:
https://github.com/CarllosEduardo07/code-logins/releases/tag/v1.1.0

## Prontas na versão 1.1.0

- [x] **Ordem das contas fácil de achar.** Lista numerada em Configurações, com o botão "Ordem" na tela
      inicial. Decidido: a troca só acontece quando a conta em uso chega ao limite, mesmo que a 1ª renove
      antes.
- [x] **Trocar o ícone de idioma.** Agora é o símbolo `文A`.

## Novidades e melhorias

### Pequenas

- [ ] **Avisar quando um limite renovar.** Notificação quando uma conta que estava no fim volta a ter uso.

### Médias

- [ ] **Continuar o trabalho sozinho quando uma conta renovar.** Caso: todas as contas chegam ao limite
      durante a noite e os terminais ficam parados até alguém digitar "continua".
      - O Claude Code já faz parte disso, desde a versão 2.1.234: no limite de 5 horas, a conversa aberta
        espera e continua sozinha. Vem ativado. Fica em `/config`, "Continue automatically at usage limit".
        Documentação: https://code.claude.com/docs/en/interactive-mode#wait-for-a-usage-limit-to-reset
      - Não continua se: o terminal foi fechado; o computador dormiu mais de uns 30 minutos e o limite
        renovou nesse tempo (aí pede Enter); a renovação está a mais de 24 horas; já continuou 3 vezes
        seguidas; ou a tarefa parou num pedido de permissão.
      - O que o Code Logins pode somar: o terminal espera a conta em que parou, mesmo que outra renove
        antes. O app trocaria para a primeira que renovar e mandaria "continue" às conversas paradas.
      - Caminho provável: o canal de mensagens entre sessões do Claude Code, que aceita texto de um
        programa e acorda uma conversa parada. No Windows ele exige um código próprio de cada sessão, que
        só um hook dentro dela enxerga; o app teria de instalar esse hook, com autorização.
        Documentação: https://code.claude.com/docs/en/cross-session-messaging
      - Testar antes, com contas falsas ou de teste: se a mensagem chega durante a espera do limite, se a
        conversa já usa a conta nova depois da troca e o que ocorre em sessões que dispensam permissões
        (nelas a mensagem pode ficar retida para aprovação).
      - Desligado por padrão, com escolha de quais pastas podem continuar sozinhas: gasta limite sem
        ninguém olhando. Opcional: manter o computador acordado enquanto espera.
- [ ] **Backup das contas.** Exportar e importar com senha, para trocar de computador.
- [ ] **Dividir os arquivos ainda grandes.** 12 passam de 1.000 linhas. O maior é
      `src-tauri/src/switch_transaction.rs`, com 2.383.

### Grande

- [ ] **Outros provedores.** Primeiro o Codex (OpenAI), depois o Gemini. Antes, separar no código o que é
      só do Claude.

## Manutenção

- [ ] **Testes no Node 26.** Sete testes falham neste PC, que usa o Node 26, por causa do `localStorage`
      próprio dele. No GitHub passam, com o Node 22. Contorno: `NODE_OPTIONS=--no-experimental-webstorage`.
- [ ] **Atualizar bibliotecas.** Os 7 PRs do Dependabot, robô do GitHub, foram fechados e as branches
      apagadas em 27/12/2026, sem aplicar as atualizações. Dá para reabrir pela página de cada PR.
      - Passavam nos testes: #1, #2, #3, #4 e #5. O #1 inclui o Tauri; vale começar por ele.
      - Falhavam: #6 (`vitest`) e #7 (`jsdom`), usados só em testes.
      - O robô continua ligado e abre PRs novos, com branches novas, quando saírem outras versões.
- [x] **Proteção da `main`.** Ligada em 27/12/2026, por enquanto. Mudanças entram por PR com os testes
      passando, sem precisar de aprovação. O dono pode enviar direto, para coisas simples como este arquivo.
      Para desligar: Settings > Branches, no GitHub.
- [x] **Commits com o e-mail anônimo do GitHub.** Configurado só neste projeto.

## Cuidados

- [ ] **Fazer backup da chave que assina as atualizações.** Sem ela, nenhum app instalado pode ser atualizado de novo. Nunca enviar a ninguém nem
      colocar no repositório.
- [ ] **Não apagar `%APPDATA%\cc-logins` ainda.** São os dados do CC Logins e servem de cópia de segurança
      das contas até o Code Logins estar em uso há alguns dias.
