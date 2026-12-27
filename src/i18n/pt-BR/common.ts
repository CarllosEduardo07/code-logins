import { PRODUCT } from "@/lib/product";
import type { Age, When } from "@/lib/words";
import type { Messages } from "../en";

const isOne = (clock: string) => /^0?1:/.test(clock);
/** "às 16:05", but "à 01:05". */
const at = (clock: string) => `${isOne(clock) ? "à" : "às"} ${clock}`;
/** The same after "por volta" and "cerca": "das 16:05", "da 01:05". */
export const ofClock = (clock: string) => `${isOne(clock) ? "da" : "das"} ${clock}`;

const when = (w: When): string => {
  switch (w.kind) {
    case "time":
      return w.about ? `por volta ${ofClock(w.clock)}` : at(w.clock);
    case "tomorrow":
      return w.clock === null ? "amanhã" : `amanhã ${at(w.clock)}`;
    case "weekday":
      return `${/^(sábado|domingo)/.test(w.day) ? "no" : "na"} ${w.day}`;
    case "date":
      return `em ${w.day}`;
  }
};

/** The same for a time that is already text: "às 16:40", "em 26 dez, 13:30". */
export const atText = (text: string) => (/^\d{1,2}:/.test(text) ? at(text) : `em ${text}`);

const days = (n: number) => (n === 1 ? "1 dia" : `${n} dias`);

const ago = (age: Age): string => {
  switch (age.unit) {
    case "now":
      return "agora mesmo";
    case "minute":
      return `há ${age.n} min`;
    case "hour":
      return `há ${age.n} h`;
    case "day":
      return `há ${days(age.n)}`;
  }
};

export const common: Messages["common"] = {
  mode: { used: "usado", left: "restante" },
  percent: (n, mode) => `${n}% ${mode === "left" ? "restante" : "usado"}`,
  moneyLeft: (amount) => `${amount} restantes`,
  moneySpent: (amount) => `${amount} gastos`,
  limits: { fiveHour: "5 horas", week: "Semana" },
  noUsage: "Ainda sem dados de uso",
  notUsedYet: "Ainda não usada",
  startsWhenUsed: "Começa quando você usar",

  account: "Conta",
  anotherAccount: "outra conta",
  accountNumber: (n) => `conta ${n}`,
  autoSwitch: "Troca automática",
  switch: "Trocar",
  switchTo: (name) => `Trocar para ${name}`,
  switchNow: "Trocar agora",
  stay: "Ficar por 1 hora",
  addAccount: "Adicionar conta",
  addAnAccount: "Adicionar uma conta",
  addAnother: "Adicionar outra conta",
  signIn: "Entrar",
  renew: "Renovar",
  tryAgain: "Tentar de novo",
  close: "Fechar",
  open: `Abrir o ${PRODUCT}`,
  quit: `Sair do ${PRODUCT}`,
  resumeAuto: "Retomar troca automática",

  signedOut: "Desconectada",
  signedOutName: (name) => `${name} está desconectada`,
  signInEnded: "O login expirou",
  someoneElse: "Conectada como outra conta",
  claudeSomeoneElse: "O Claude Code está conectado a outra conta",
  wrongSignIn: "Login errado",
  carriesOn: "Nada se perdeu. Entre de novo e tudo continua.",
  paused: "Pausada",
  empty: "Esgotada",
  everythingEmpty: "Todas as contas estão esgotadas",
  low: "No fim",
  next: "Próxima",
  now: "Agora",
  lastKnown: "Última leitura",
  inUseNow: "Em uso agora",
  noAccounts: "Nenhuma conta ainda",
  cantLoad: "Não foi possível carregar suas contas",
  readingAccounts: "Lendo suas contas",
  loading: "Carregando",
  checking: "Verificando",
  waiting: "Aguardando…",
  adding: "Adicionando…",
  noCredit: "Sem crédito",
  noEstimate: "Ainda sem estimativa",
  fasterThanWeek: "Uso acima do ritmo da semana",
  goodPace: "Bom ritmo para a semana",
  halfway: "Uma troca parou no meio",
  halfwayText: `Suas contas estão seguras. Reinicie o ${PRODUCT} para concluir a troca.`,

  outcome: {
    emptyNow: (mode) => (mode === "left" ? "Esgotada agora" : "No limite agora"),
    emptyAnyMinute: (mode) => (mode === "left" ? "Esgota a qualquer momento" : "No limite a qualquer momento"),
    emptyAt: (mode, w) => `${mode === "left" ? "Esgota" : "No limite"} ${when(w)}`,
    autoSwitchAt: (w) => `Troca automática ${when(w)}`,
    lastsUntilReset: "Dura até renovar",
    nothingLeft: "Tudo usado",
    lastsTheMonth: "Dura o mês todo",
    byMonthEnd: (amount) => `Cerca de ${amount} até o fim do mês`,
    runsOutAbout: (day) => `Acaba por volta de ${day}`,
  },

  time: {
    when,
    days,
    ago: (age) => {
      const text = ago(age);
      return text.charAt(0).toUpperCase() + text.slice(1);
    },
    updated: (age) => `Atualizado ${ago(age)}`,
    updatedAgo: (span) => `Atualizado há ${span}`,
    now: "agora",
    minutes: (n) => `${n} min`,
    hours: (n) => `${n} h`,
    hoursMinutes: (h, min) => `${h} h ${min} min`,
  },

  errors: {
    byKind: {
      notConfigured: "Ainda não há contas aqui.",
      unreachable: "Não foi possível falar com o Claude. Verifique sua conexão e tente de novo.",
      credential: "Há um problema com um login salvo.",
      busy: "Outro aplicativo está usando suas contas agora. Tente de novo daqui a pouco.",
      cancelled: "Cancelado. Nada foi alterado.",
      timedOut: "O login demorou demais, então nada foi adicionado. Tente de novo quando quiser.",
      prerequisiteMissing: `O Claude Code não está instalado ou o ${PRODUCT} não o encontrou. Instale-o e tente de novo.`,
      noTerminalAvailable: "Não foi possível abrir uma janela de login neste computador. Cole uma chave ou um token.",
      alreadyRegistered: "Essa conta já está aqui, então não havia nada a adicionar.",
      cannotDisableActive: "Esta é a conta em uso. Troque para outra antes de pausá-la.",
      cannotRemoveActive: "Esta é a conta em uso. Troque para outra antes de removê-la.",
      invalidInput: "Não dá para usar isso como está.",
      reloginRequired: "Primeiro é preciso entrar de novo nesta conta. Entre e depois troque.",
      recoveryRequired: `Uma troca parou no meio. Reinicie o ${PRODUCT} primeiro.`,
      settingsConflict: "Suas configurações mudaram em outro lugar ao mesmo tempo. Tente de novo.",
      internal: "Algo deu errado.",
    },
    // The reason stays as the backend wrote it, after the part everyone can read.
    withDetail: (text, detail) => `${text} (${detail})`,
    unexpected: (fallback) => fallback,
  },
};
