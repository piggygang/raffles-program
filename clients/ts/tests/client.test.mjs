// The built client against the IDL it was generated from.
//
// Nothing here names an instruction, an account or an event: every name
// comes from the IDL, or from the generator's lists of the accounts it places
// (scripts/argument-accounts.mjs) and of the addresses it adds
// (scripts/unlisted-addresses.mjs). So the tests cover whatever the program's
// interface holds, and need no change when it grows.

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import {
  createNoopSigner,
  getAddressDecoder,
  getAddressEncoder,
  getProgramDerivedAddress,
  isSignerRole,
  isWritableRole,
} from "@solana/kit";

import * as client from "../dist/index.js";
import { ARGUMENT_ACCOUNTS } from "../scripts/argument-accounts.mjs";
import { UNLISTED_ADDRESSES } from "../scripts/unlisted-addresses.mjs";
import { camelCase, constantCase, createReference, pascalCase } from "./reference.mjs";

const idl = JSON.parse(readFileSync(new URL("../idl/raffles.json", import.meta.url), "utf8"));
const program = pascalCase(idl.metadata.name);
const PROGRAM = constantCase(idl.metadata.name);

const accounts = idl.accounts ?? [];
const events = idl.events ?? [];
const instructions = idl.instructions ?? [];
const eventNames = new Set(events.map((event) => event.name));
const accountNames = new Set(accounts.map((account) => account.name));
// Anchor lists an account's and an event's fields among the types.
const records = (idl.types ?? []).filter(
  (type) => !eventNames.has(type.name) && !accountNames.has(type.name),
);

/** The export `name`, which has to exist. */
function exported(name) {
  assert.ok(name in client, `the client exports no ${name}`);
  return client[name];
}

test("the client is the IDL's program, at its version", () => {
  assert.equal(exported(`${PROGRAM}_PROGRAM_ADDRESS`), idl.address);
  assert.equal(client.VERSION, idl.metadata.version);
});

test("the package exports the IDL of record", () => {
  const manifest = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));
  const record = readFileSync(new URL("../../../idls/raffles.json", import.meta.url));

  assert.equal(manifest.exports["./idl.json"], "./idl/raffles.json");
  assert.deepEqual(readFileSync(new URL("../idl/raffles.json", import.meta.url)), record);
  assert.equal(manifest.version, idl.metadata.version);
});

test("every record's codec reads and writes Borsh as the IDL lays it out", () => {
  const reference = createReference(idl);
  for (const { name } of records) {
    const value = reference.sampleDefined(name);
    const bytes = reference.definedBytes([], name, value);

    assert.deepEqual(exported(`get${name}Decoder`)().decode(bytes), value, name);
    assert.deepEqual(exported(`get${name}Encoder`)().encode(value), bytes, name);
  }
});

test("every event's codec reads and writes the event as the program emits it", () => {
  const reference = createReference(idl);
  const identify = events.length > 0 ? exported(`identify${program}Event`) : undefined;
  for (const { name, discriminator } of events) {
    const value = reference.sampleDefined(name);
    const bytes = reference.definedBytes(discriminator, name, value);

    assert.deepEqual(exported(`${constantCase(name)}_EVENT_DISCRIMINATOR`), Uint8Array.from(discriminator));
    assert.deepEqual(exported(`parse${name}Event`)(bytes), value, name);
    assert.deepEqual(exported(`get${name}EventEncoder`)().encode(value), bytes, name);
    assert.equal(identify(bytes), exported(`${program}Event`)[name], name);
    // In an event instruction the tag comes first.
    const instructionData = Uint8Array.from([...client.EVENT_TAG, ...bytes]);
    assert.deepEqual(client.getEventData(instructionData), bytes, name);
  }
});

test("every account's codec reads and writes the account as the program stores it", () => {
  const reference = createReference(idl);
  for (const { name, discriminator } of accounts) {
    const value = reference.sampleDefined(name);
    const bytes = reference.definedBytes(discriminator, name, value);

    assert.deepEqual(
      exported(`get${name}Decoder`)().decode(bytes),
      { discriminator: Uint8Array.from(discriminator), ...value },
      name,
    );
    assert.deepEqual(exported(`get${name}Encoder`)().encode(value), bytes, name);
  }
});

test("every instruction's data is its discriminator, then its arguments", () => {
  const reference = createReference(idl);
  for (const { name, discriminator, args } of instructions) {
    const type = pascalCase(name);
    const value = reference.sampleFields(args);
    const bytes = reference.fieldBytes(discriminator, args, value);

    assert.deepEqual(exported(`get${type}InstructionDataEncoder`)().encode(value), bytes, name);
    assert.deepEqual(
      exported(`get${type}InstructionDataDecoder`)().decode(bytes),
      { discriminator: Uint8Array.from(discriminator), ...value },
      name,
    );
    assert.equal(
      exported(`identify${program}Instruction`)(bytes),
      exported(`${program}Instruction`)[type],
      name,
    );
    assert.equal(typeof exported(`get${type}Instruction`), "function", name);
  }
});

/**
 * What a caller passes to an instruction's builder, and where each of its
 * accounts then has to be: where the IDL fixes or derives it, where the
 * generator places it, or where the caller put it.
 */
async function plan({ name, accounts: instructionAccounts, args }, reference, address) {
  const utf8 = new TextEncoder();
  const input = reference.sampleFields(args);
  const byName = new Map(instructionAccounts.map((account) => [account.name, account]));
  const placed = new Map();
  let atArguments = 0;

  // A seed that is a field of an account, or of a struct argument: only the
  // data could give it, so the IDL's derivation is none a builder can
  // follow, and the caller passes the account. A `PrizeEntry` that
  // `create_raffle` reads is one: its seeds are its own kind and address.
  const derivable = (pda) => pda.seeds.every((seed) => seed.kind === "const" || !seed.path.includes("."));

  /** A seed's bytes: a constant, an argument, or another account's address. */
  const seedBytes = async (seed) => {
    if (seed.kind === "const") return Uint8Array.from(seed.value);
    if (seed.kind === "account") {
      const account = byName.get(seed.path);
      if (!account) throw new Error(`${name}: the seed ${JSON.stringify(seed)} names no account`);
      return getAddressEncoder().encode(await place(account));
    }
    const arg = seed.kind === "arg" ? args.find((each) => each.name === seed.path) : undefined;
    // As a seed, a key or a number is its Borsh bytes. A string or a list
    // isn't: Borsh puts its length in front.
    if (!arg || !(arg.type === "pubkey" || /^[iu](8|16|32|64|128)$/.test(arg.type))) {
      throw new Error(`${name}: the seed ${JSON.stringify(seed)} isn't covered`);
    }
    return reference.fieldBytes([], [arg], input);
  };

  /** The address the IDL derives: under the program, or under the one it names. */
  const derive = async (pda) => {
    let programAddress = idl.address;
    if (pda.program) {
      if (pda.program.kind !== "const") {
        throw new Error(`${name}: an address under a program that ${pda.program.kind} names isn't covered`);
      }
      programAddress = getAddressDecoder().decode(Uint8Array.from(pda.program.value));
    }
    const seeds = [];
    for (const seed of pda.seeds) seeds.push(await seedBytes(seed));
    return (await getProgramDerivedAddress({ programAddress, seeds }))[0];
  };

  const locate = async (account) => {
    if (account.accounts) throw new Error(`${name}: nested accounts aren't covered`);
    // The IDL fixes the address, so the caller passes nothing.
    if (account.address) return account.address;
    // Nor for an address the IDL derives, an optional account's included:
    // the builder places what it can.
    if (account.pda && derivable(account.pda)) return derive(account.pda);
    // The IDL doesn't say where it is, and the generator places it at the
    // address one of the arguments names.
    const atArgument = ARGUMENT_ACCOUNTS.find(
      (each) => each.instruction === name && each.account === account.name,
    );
    if (atArgument) {
      atArguments += 1;
      return input[camelCase(atArgument.argument)];
    }
    // Anchor's two event accounts, which the IDL names without an address:
    // the generator places them (docs/events.md, section 1).
    if (account.name === "event_authority") {
      return (
        await getProgramDerivedAddress({ programAddress: idl.address, seeds: [utf8.encode("__event_authority")] })
      )[0];
    }
    if (account.name === "program") return idl.address;
    const given = address();
    input[camelCase(account.name)] = account.signer ? createNoopSigner(given) : given;
    return given;
  };

  /** Each account once: a seed can name one that comes later. */
  async function place(account) {
    if (!placed.has(account.name)) {
      // Reserved first, so a derivation that named itself would stop here.
      placed.set(account.name, undefined);
      placed.set(account.name, await locate(account));
    }
    const where = placed.get(account.name);
    if (where === undefined) throw new Error(`${name}: ${account.name} derives from itself`);
    return where;
  }

  const expected = [];
  for (const account of instructionAccounts) expected.push(await place(account));
  return { input, expected, atArguments };
}

/** Addresses no two accounts of a test share. */
function addresses() {
  let next = 0;
  return () => {
    next += 1;
    return getAddressDecoder().decode(Uint8Array.from({ length: 32 }, (_, index) => (next * 17 + index) % 256));
  };
}

test("every instruction's builder places the accounts as the IDL does", async () => {
  const reference = createReference(idl);
  const address = addresses();
  let atArguments = 0;

  for (const instruction of instructions) {
    const { name, accounts: instructionAccounts } = instruction;
    const type = pascalCase(name);
    const { input, expected, atArguments: placedAtArguments } = await plan(instruction, reference, address);
    atArguments += placedAtArguments;

    const build = client[`get${type}InstructionAsync`] ?? exported(`get${type}Instruction`);
    const built = await build(input);

    assert.equal(built.programAddress, idl.address, name);
    assert.deepEqual(
      built.accounts.map((account) => account.address),
      expected,
      name,
    );
    instructionAccounts.forEach((account, index) => {
      const { role } = built.accounts[index];
      assert.equal(isSignerRole(role), account.signer === true, `${name}: ${account.name} signs`);
      assert.equal(isWritableRole(role), account.writable === true, `${name}: ${account.name} is writable`);
    });
  }
  // Every account the generator places is one the IDL still has.
  assert.equal(atArguments, ARGUMENT_ACCOUNTS.length);
});

test("an address that no instruction names is the one its seeds derive", async () => {
  const address = addresses();
  const constants = new Map((idl.constants ?? []).map((constant) => [constant.name, constant]));
  const listed = new Set(instructions.flatMap((instruction) => instruction.accounts.map((each) => each.name)));

  for (const { account, prefix, seeds } of UNLISTED_ADDRESSES) {
    // An instruction that names the account gives the IDL its address, and
    // the list is for the ones that none does.
    assert.equal(listed.has(account), false, `${account} is an account of an instruction's`);
    const constant = constants.get(prefix);
    assert.equal(constant?.type, "bytes", `${prefix} is a seed prefix of the IDL's`);

    const given = Object.fromEntries(seeds.map((seed) => [camelCase(seed), address()]));
    const expected = await getProgramDerivedAddress({
      programAddress: idl.address,
      seeds: [
        Uint8Array.from(JSON.parse(constant.value)),
        ...seeds.map((seed) => getAddressEncoder().encode(given[camelCase(seed)])),
      ],
    });

    const find = exported(`find${pascalCase(account)}Pda`);
    assert.deepEqual(await find(given), expected, account);
    // Each seed counts: with two of them changed over, it is another address.
    if (seeds.length > 1) {
      const [first, second] = seeds.map(camelCase);
      const swapped = { ...given, [first]: given[second], [second]: given[first] };
      assert.notDeepEqual(await find(swapped), expected, account);
    }
  }
});

test("an optional account that isn't passed is the program's own address", async () => {
  const reference = createReference(idl);
  const address = addresses();

  for (const instruction of instructions) {
    const { name, accounts: instructionAccounts } = instruction;
    if (!instructionAccounts.some((account) => account.optional)) continue;
    const { input, expected } = await plan(instruction, reference, address);
    // The builder that derives nothing: every account by its address, but
    // for the optional ones.
    instructionAccounts.forEach((account, index) => {
      const key = camelCase(account.name);
      if (account.optional) delete input[key];
      else input[key] ??= expected[index];
    });

    const built = exported(`get${pascalCase(name)}Instruction`)(input);

    instructionAccounts.forEach((account, index) => {
      const { address: placed, role } = built.accounts[index];
      if (!account.optional) return assert.equal(placed, expected[index], `${name}: ${account.name}`);
      // Anchor reads the program's address in an optional account's place
      // as none. It is never written, and signs nothing.
      assert.equal(placed, idl.address, `${name}: ${account.name}`);
      assert.equal(isSignerRole(role) || isWritableRole(role), false, `${name}: ${account.name}`);
    });
  }
});

test("every error has its code", () => {
  for (const { name, code } of idl.errors ?? []) {
    assert.equal(exported(`${PROGRAM}_ERROR__${constantCase(name)}`), code, name);
  }
});

test("every constant has its value", () => {
  for (const { name, type, value } of idl.constants ?? []) {
    const constant = exported(name);
    if (type === "bytes") {
      assert.deepEqual(constant, Uint8Array.from(JSON.parse(value)), name);
    } else if (type === "string") {
      assert.equal(constant, JSON.parse(value), name);
    } else {
      assert.equal(BigInt(constant), BigInt(value), name);
    }
  }
});

test("the event tag is Anchor's, and only an instruction that starts with it is an event", () => {
  // Anchor reads the hash's first eight bytes as a number and writes it
  // little-endian, which reverses them.
  const tag = createHash("sha256").update("anchor:event").digest().subarray(0, 8).reverse();

  assert.deepEqual(client.EVENT_TAG, Uint8Array.from(tag));
  assert.deepEqual(client.getEventData(Uint8Array.from([...tag, 1, 2, 3])), Uint8Array.from([1, 2, 3]));
  // An instruction's own data starts with its discriminator.
  assert.ok(instructions.length > 0);
  for (const { name, discriminator } of instructions) {
    assert.equal(client.getEventData(Uint8Array.from(discriminator)), undefined, name);
  }
  assert.equal(client.getEventData(Uint8Array.from(tag.subarray(0, 7))), undefined);
  assert.equal(client.getEventData(new Uint8Array()), undefined);
});
