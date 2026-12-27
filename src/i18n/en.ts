/**
 * English, the source of truth: its keys and their parameters are what every
 * other language has to provide, checked by the compiler.
 *
 * A message is a whole sentence, or a function that returns one. Never join
 * pieces of a sentence in a component: the pieces are in another order in
 * another language.
 */

import { app } from "./en/app";
import { common } from "./en/common";
import { folders } from "./en/folders";
import { headline, home } from "./en/home";
import { settings } from "./en/settings";
import { usage } from "./en/usage";
import { widget } from "./en/widget";

export const en = { app, common, folders, headline, home, settings, usage, widget };

/** The same keys and parameters, with any text. */
type Widen<T> = T extends string
  ? string
  : T extends (...args: infer A) => infer R
    ? (...args: A) => Widen<R>
    : T extends object
      ? { [K in keyof T]: Widen<T[K]> }
      : T;

export type Messages = Widen<typeof en>;
