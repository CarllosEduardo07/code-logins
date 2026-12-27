import { PRODUCT } from "@/lib/product";
import type { Messages } from "../en";
import { atText, common, ofClock } from "./common";

const word = (mode: "used" | "left") => (mode === "left" ? "restante" : "usado");

export const widget: Messages["widget"] = {
  sample: "Dados de exemplo. Estas não são suas contas reais.",
  noneInUse: "Nenhuma conta em uso",
  needsRestart: "Precisa reiniciar",
  takesSeconds: "Leva alguns segundos.",
  accountsSafe: "Elas estão seguras. Tente de novo daqui a pouco.",
  switching: "Trocando",
  apiKey: "Chave de API",
  company: "Empresa",

  tab: {
    waiting: "aguarde",
    credits: "créditos",
    spent: "gastos",
    left: "restam",
    add: "incluir",
    loading: "lendo",
    retry: "repetir",
    none: "nenhuma",
    restart: "reiniciar",
    signIn: "entrar",
    inSeconds: (seconds) => `em ${seconds}s`,
    old: (age) => `há ${age}`,
    addFirst: `${PRODUCT}. Nenhuma conta ainda. Abra o aplicativo para adicionar uma.`,
    state: (words) => `${PRODUCT}. ${words}. Abrir`,
    switchingIn: (seconds) => `Trocando em ${seconds} segundo${seconds === 1 ? "" : "s"}`,
    runningLow: (accounts) => `Quase no fim: ${accounts}`,
    open: "Abrir",
  },

  big: {
    creditsSpent: "gastos em créditos",
    creditsLeft: (of) => `restantes de ${of} em créditos`,
    spent: (estimated) => `gastos este mês, ${estimated ? "estimativa" : "sem limite"}`,
    left: (of, prepaid, estimated) => `restantes de ${of}${prepaid ? " pré-pagos" : " este mês"}${estimated ? ", estimativa" : ""}`,
    model: (name, mode) => `${word(mode)} do ${name} esta semana`,
    week: (mode) => `${word(mode)} esta semana`,
    fiveHour: (mode) => `${word(mode)} do limite de 5 horas`,
    lastSeen: (mode, age) => `${mode ? `${word(mode)}, ` : ""}última\u00a0leitura${age ? ` há\u00a0${age}` : ""}`,
  },

  refill: {
    anyMinute: "Renova a qualquer momento",
    inTime: (countdown) => `em ${countdown}`,
  },

  signInEnds: {
    now: "O login precisa ser renovado",
    withinDay: "O login expira em menos de um dia",
    inDays: (n) => `Login expira em ${common.time.days(n)}`,
  },

  spoken: {
    inUse: "em uso",
    signedOut: "desconectada",
    wrongSignIn: "login errado",
    paused: "pausada",
    noUsage: "ainda sem dados de uso",
    empty: "esgotada",
    low: "no fim",
    next: "próxima",
    updated: (age) => `atualizado há ${age ?? "algum tempo"}`,
  },

  lasts: {
    noUsage: "Ainda sem dados de uso.",
    autoOff: "A troca automática está desativada.",
    onCredits: (refill) => `Seu plano está esgotado${refill ? ` até ${refill}` : ""}. Agora você paga com créditos.`,
    neverEnds: "Nenhum limite definido, então nunca se esgota.",
    unknown: "Ainda não dá para dizer quanto dura.",
    empty: (refill) => `Esgotada${refill ? ` até ${refill}` : ""}.`,
    full: "Cheia.",
    enough: (mode) => (mode === "left" ? "Dá até renovar." : "Tranquilo até renovar."),
    takesOver: (next) => `${next} assume agora.`,
    almostEmpty: "Quase no fim.",
    until: (at, next) => {
      const when = at.kind === "time" ? `cerca ${ofClock(at.clock)}` : at.kind === "tomorrow" ? common.time.when(at) : at.day;
      return `Até ${when}${next ? `, depois ${next}` : ""}.`;
    },
  },

  notice: {
    halfway: `Uma troca parou no meio. ${common.halfwayText}`,
    switchingTo: (name) => `Trocando para ${name}`,
    mismatchText: "Troque para a conta que você quer e tudo se acerta.",
    emptyUntil: (at) => `Esgotadas até ${at}`,
    firstResets: (at) => `Todas as contas estão esgotadas. A primeira renova ${atText(at)}.`,
    noResetKnown: "Ainda não se sabe quando a primeira renova.",
    mayBeOld: "Estes números podem estar desatualizados",
    limited: `O Claude está limitando as consultas de uso. O ${PRODUCT} tenta de novo sozinho.`,
    noNumbers: `O Claude não enviou números desta vez. O ${PRODUCT} continua tentando.`,
    offline: `Não foi possível falar com o Claude agora. O ${PRODUCT} continua tentando.`,
    staying: (until) => (until ? `Ficando aqui até ${until}` : "Ficando aqui por enquanto"),
    startsAgain: "Depois disso a troca automática volta.",
    startNow: "Reativar agora",
    justSwitched: (until) => `Acabou de trocar. Fica aqui pelo menos ${until ? `até ${until}` : "por um tempo"}.`,
  },

  look: {
    addText: "Adicione uma e ela aparece aqui.",
    pickOne: "Escolha uma para usar.",
    seeAll: "Ver todas as contas",
    takesOver: (name, seconds) => `${name} assume ${seconds === 0 ? "agora" : `em\u00a0${seconds}s`}`,
    accountNumber: (n) => `Conta ${n}`,
    credits: "Créditos",
    prepaid: "Pré-pago",
    thisMonth: "Este mês",
    spentNoLimit: (estimated) => `Gastos${estimated ? ", estimativa" : ""}, sem limite`,
    leftOf: (of, until) => `Restam, de ${of}${until ? `, até ${until}` : ""}`,
  },

  row: {
    limited: "O Claude está limitando as consultas",
    skipped: "Só troca manual",
    creditsSpent: "Créditos gastos, plano esgotado",
    creditsLeft: "Créditos restantes, plano esgotado",
    spentNote: (estimated) => (estimated ? "Gasto estimado" : "Gasto sem limite"),
    leftOf: (of, prepaid) => `Restam, de ${of}${prepaid ? " pré-pagos" : ""}`,
    spent: "Gastos",
    left: "Restam",
    of: (of, until) => `de ${of}${until ? `, até ${until}` : ""}`,
    noLimitUntil: (until) => `Sem limite definido${until ? `, até ${until}` : ""}`,
    wait: "Aguarde",
    pause: "Pausar",
    resume: "Retomar",
    pauseTip: "Fazer a troca automática ignorar esta conta",
    resumeTip: "Deixar a troca automática usar esta conta de novo",
    openIn: `Abrir no ${PRODUCT}`,
  },

  panel: {
    addText: "Adicione sua primeira conta no aplicativo.",
    // The end is cut when the name is long, so the time comes first.
    movingTo: (name, seconds) => (seconds ? `Troca em ${seconds}s: ${name}` : `Trocando agora: ${name}`),
    whatIs: (mode) => (mode === "left" ? "O que resta" : "O que foi usado"),
    settings: "Configurações",
    stayHere: "Ficar aqui por 1 hora",
    hide: "Ocultar o widget e usar o ícone perto do relógio",
    check: "Verificar os números agora",
    checkAgainIn: (seconds) => `Verificar de novo em ${seconds}s`,
    close: "Fechar (Esc)",
    otherAccounts: "Suas outras contas",
    more: "Mais",
    evenly: "A marca é onde você estaria se usasse em ritmo constante",
  },

  grip: {
    label: "Posição do widget",
    at: (percent) => `${percent}% da altura da tela`,
    drag: "Arraste para subir ou descer",
  },

  done: {
    checked: "Verificado agora mesmo",
    newest: "Estes são os números mais recentes",
    sample: "Dados de exemplo não podem ser verificados",
  },

  failed: {
    busy: "Outro programa está usando suas contas agora. Tente de novo daqui a pouco.",
    needsSignIn: "Primeiro é preciso entrar de novo nessa conta.",
    switch: "Não foi possível trocar de conta.",
    change: "Não foi possível alterar essa conta.",
    stay: "Não foi possível ficar nesta conta.",
    resume: "Não foi possível retomar a troca automática.",
    auto: "Não foi possível alterar a troca automática.",
    hide: "Não foi possível ocultar o widget.",
    check: "Não foi possível verificar agora.",
  },
};
