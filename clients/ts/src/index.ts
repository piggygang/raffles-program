/**
 * The TypeScript client of the PiggyGang Raffles program at one release.
 *
 * Everything under `./generated` is Codama's reading of the program's IDL,
 * `idls/raffles.json`: instruction builders and parsers, account, event and
 * type codecs, the errors and the constants. `./events` and `./draw` are
 * written by hand: what an event instruction is, and the seed of a draw's
 * request and its winning entry, none of which an IDL can say.
 */

export * from "./draw.js";
export * from "./events.js";
export * from "./generated/index.js";
export * from "./release.js";
