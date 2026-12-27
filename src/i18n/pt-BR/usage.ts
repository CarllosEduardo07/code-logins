import type { Messages } from "../en";
import type { Part } from "../en/usage";

const during: Record<Part, string> = { night: "de madrugada", morning: "de manhã", afternoon: "à tarde", evening: "à noite" };

export const usage: Messages["usage"] = {
  reading: "Lendo seu histórico",
  range: "Período",
  ranges: {
    "24h": { label: "24 horas", over: "Nas últimas 24 horas", ago: "há 24 horas" },
    "7d": { label: "7 dias", over: "Nos últimos 7 dias", ago: "há 7 dias" },
    "30d": { label: "30 dias", over: "Nos últimos 30 dias", ago: "há 30 dias" },
    all: { label: "Tudo", over: "Em todo o histórico", ago: null },
  },

  didShare: (name, share) => `${name} fez ${share}% do trabalho`,
  reached: (name, peak) => `${name} chegou a ${peak}% no máximo`,
  nothing: "Nada registrado ainda",
  nothingText: "Seu uso é registrado a partir de agora, então isto se preenche sozinho.",
  notMuch: "Ainda aconteceu pouca coisa",
  taller: (over) => `${over}. Quanto mais alto, mais a conta foi usada.`,

  tip: (name, peak) => `${name}: ${peak === null ? "não medido" : `${peak}% usado`}`,
  average: "Uso médio",
  highest: "Máximo",
  timesHit: "Vezes no limite",
  highestOf: (peak) => `Máximo ${peak}%`,
  noUsage: "Sem uso",
  noneInTime: "Nada registrado neste período",
  hitTimes: (n) => `, chegou ao limite ${n} ${n === 1 ? "vez" : "vezes"}`,
  hit: "Chegou ao limite",
  asChart: "Mostrar o gráfico",
  asTable: "Mostrar como tabela",

  spentThisMonth: (name, amount) => `${name}: ${amount} este mês`,
  noLimit: "Sem limite definido.",
  left: (amount, of) => `Restam ${amount}${of ? ` de ${of}` : ""}.`,
  estimated: "Estimativa feita neste computador.",
  reported: "Informado pelo Claude.",
  seeSpending: "Ver gastos",

  whenMost: (name) => (name ? `Quando você mais usa ${name}` : "Quando você mais usa o Claude"),
  busiest: (day, part) => `Maior uso: ${day} ${during[part]}, nas últimas 2 semanas`,
  fillsIn: "Isto se preenche após alguns dias de uso.",
  parts: { night: "Madrug.", morning: "Manhã", afternoon: "Tarde", evening: "Noite" },
  slot: (day, part) => `${day} ${during[part]}`,
  notMeasured: "Não medido",
  share: (n) => `${n}% do seu uso`,

  hardlyUsed: (name) => `${name} quase não é usada.`,
  idlePaused: "Está pausada, então nada troca para ela.",
  neverAbove: (n) => `Nunca passou de ${n}%.`,
  resumeIt: "Retomar",
  hitDays: (n) => `Uma conta chegou ao limite em ${n === 1 ? "1 dia" : `${n} dias`} dos últimos 30.`,
  switchBefore: (threshold) => `Trocar antes de ${threshold}% diminui isso.`,
  sameHour: (n) => `${n} contas renovam na mesma hora.`,
  sameHourText: "Todas voltam de uma vez, e depois você espera muito. Pausar uma por um tempo espalha as renovações.",
  spread: "Suas contas renovam em horários diferentes.",
  spreadText: "Isso é bom: quase sempre há uma pronta.",

  detail: {
    title: (name) => `${name} em detalhes`,
    compare: "Comparar com",
    nobody: "nenhuma",
    open: "Abrir os detalhes",
    nothing: "Nada registrado",
    noneInTime: "Nenhum uso registrado neste período.",
    summary: (average, peak) => `${average}% usado em média, ${peak}% no máximo.`,
    checks: (n) => `${n} ${n === 1 ? "consulta" : "consultas"}.`,
    days: (n) => `Medido em ${n} ${n === 1 ? "dia" : "dias"}.`,
    line: (threshold) => `A linha pontilhada é ${threshold}%, onde a troca automática muda de conta.`,
    beside: (name) => `Ao lado de ${name}`,
    dashed: (name) => `A linha tracejada é ${name}.`,
    shortOnly: "Cada limite em separado só é guardado nos períodos curtos. Escolha 24 horas ou 7 dias para ver.",
  },
};
