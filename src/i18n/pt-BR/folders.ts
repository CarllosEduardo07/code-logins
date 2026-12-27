import type { Messages } from "../en";

const count = (n: number) => `${n} ${n === 1 ? "pasta" : "pastas"}`;

export const folders: Messages["folders"] = {
  looking: "Procurando suas pastas",
  cantLook: "Não foi possível procurar suas pastas",
  cantLookText: "Algo deu errado ao ler as conversas do Claude Code.",
  cantLink: "Não foi possível alterar essa pasta.",

  none: "Nenhuma pasta ainda",
  noneText: "Use o Claude Code em qualquer pasta e ela aparece aqui sozinha.",
  openIn: (n) => `O Claude está aberto em ${count(n)}`,
  usedIn: (n) => `Você usa o Claude em ${count(n)}`,
  found: (someLinked, inUse) =>
    `Encontradas automaticamente neste computador. ${someLinked ? "As que não estão vinculadas" : "Todas"} usam ${inUse ?? "a conta conectada"}.`,

  yours: "Suas pastas",
  linked: "Vinculadas",
  notLinked: "Não vinculadas",
  shownOf: (shown, all) => `${shown} de ${all}`,
  cantCheck: "Não foi possível verificar",
  checkNow: "Verificar agora",
  again: (last) => `Procurar pastas de novo. Última verificação: ${last}`,
  find: "Buscar uma pasta",
  noMatch: (query) => `Nenhuma pasta corresponde a “${query}”.`,
  linkedNote: "Abra um novo terminal e inicie o Claude na pasta. As conversas já abertas continuam com a conta em que começaram.",
  missing: (n) => (n === 1 ? "1 pasta que não está mais neste computador ficou de fora." : `${n} pastas que não estão mais neste computador ficaram de fora.`),
  wsl: "Pastas dentro do WSL não aparecem na lista.",

  columns: { name: "Pasta", account: "Conta", open: "Abertas", chats: "Últimos 7 dias", used: "Último uso" },
  gone: ", não encontrada: movida, renomeada ou excluída",
  copies: (n) => `, e ${n} ${n === 1 ? "cópia git" : "cópias git"}`,
  accountFor: (folder) => `Conta para ${folder}`,
  inUse: (name) => (name ? `Em uso: ${name}` : "A conta em uso"),
  apiKey: " (chave de API)",
  inUseNow: " (em uso agora)",
  unlink: "Desvincular",
  unlinkFolder: (folder) => `Desvincular ${folder}`,
  wait: "Aguarde",
  chats: (n) => `${n} ${n === 1 ? "conversa" : "conversas"}`,
  notKnown: "Não se sabe",
};
