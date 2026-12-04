// Generates the client from the IDL of record, idls/raffles.json:
//
//   src/generated/   Codama's client: instructions, accounts, events, types,
//                    errors and constants
//   src/release.ts   the release the IDL belongs to
//   idl/raffles.json the IDL itself, which the package exports as ./idl.json
//
// Nothing it writes is committed. Run it through `npm run build`.

import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { extractPdasVisitor, rootNodeFromAnchorWithoutDefaultVisitor } from "@codama/nodes-from-anchor";
import { renderVisitor } from "@codama/renderers-js";
import {
  addPdasVisitor,
  argumentValueNode,
  assertIsNode,
  bottomUpTransformerVisitor,
  camelCase,
  constantPdaSeedNodeFromBytes,
  constantPdaSeedNodeFromString,
  createFromRoot,
  deduplicateIdenticalDefinedTypesVisitor,
  getAllInstructions,
  getAllPdas,
  getCommonInstructionAccountDefaultRules,
  instructionAccountNode,
  instructionNode,
  isNode,
  pdaNode,
  pdaSeedValueNode,
  pdaValueNode,
  programIdValueNode,
  publicKeyTypeNode,
  setFixedAccountSizesVisitor,
  setInstructionAccountDefaultValuesVisitor,
  transformU8ArraysToBytesVisitor,
  variablePdaSeedNode,
} from "codama";

import { ARGUMENT_ACCOUNTS } from "./argument-accounts.mjs";
import { SEED_NAMES } from "./seed-names.mjs";
import { UNLISTED_ADDRESSES } from "./unlisted-addresses.mjs";

const packageDir = join(dirname(fileURLToPath(import.meta.url)), "..");
const idlPath = join(packageDir, "..", "..", "idls", "raffles.json");

const idl = JSON.parse(readFileSync(idlPath, "utf8"));
const { version } = JSON.parse(readFileSync(join(packageDir, "package.json"), "utf8"));
if (idl.metadata.version !== version) {
  throw new Error(
    `package.json is at ${version}, but idls/raffles.json is the IDL of ${idl.metadata.version}: ` +
      "a release has one version (docs/releases.md)",
  );
}

// Codama's defaults for an Anchor IDL, except the two that reshape an
// instruction's arguments: they would spread a struct argument such as
// `settings` over the instruction's own fields and drop its type. The client
// keeps what the IDL says: `init_config` takes `settings`, a `ConfigSettings`,
// as the Rust client and docs/instructions.md have it.
const codama = createFromRoot(rootNodeFromAnchorWithoutDefaultVisitor(idl));

// An address has one function. Codama names a seed after the argument or the
// account its value comes from, so an address that two instructions derive
// from differently named values would get two: scripts/seed-names.mjs gives
// such a seed the name it has elsewhere.
for (const { instruction, account, seed } of SEED_NAMES) {
  const seeds = idl.instructions
    .find((each) => each.name === instruction)
    ?.accounts.find((each) => each.name === account)?.pda?.seeds;
  if (!seeds?.some((each) => each.kind !== "const" && each.path === seed)) {
    throw new Error(
      `scripts/seed-names.mjs names the seed ${seed} of ${instruction}'s ${account}, ` +
        "but the IDL derives no such account from it",
    );
  }
}
codama.update(
  bottomUpTransformerVisitor(
    SEED_NAMES.map(({ instruction, account, seed, named }) => ({
      select: `[instructionNode]${camelCase(instruction)}`,
      transform: (node) => {
        assertIsNode(node, "instructionNode");
        const [from, to] = [camelCase(seed), camelCase(named)];
        return instructionNode({
          ...node,
          accounts: node.accounts.map((each) => {
            const value = each.defaultValue;
            if (each.name !== camelCase(account) || !isNode(value, "pdaValueNode")) return each;
            assertIsNode(value.pda, "pdaNode");
            return instructionAccountNode({
              ...each,
              defaultValue: pdaValueNode(
                pdaNode({
                  ...value.pda,
                  seeds: value.pda.seeds.map((definition) =>
                    isNode(definition, "variablePdaSeedNode") && definition.name === from
                      ? variablePdaSeedNode(to, definition.type, definition.docs)
                      : definition,
                  ),
                }),
                value.seeds.map((given) => (given.name === from ? pdaSeedValueNode(to, given.value) : given)),
                value.programId,
              ),
            });
          }),
        });
      },
    })),
  ),
);

codama.update(extractPdasVisitor());

// Codama gives an address it finds derived in two ways a second function,
// named after an instruction, and only logs that it did. An address function
// is named after an account, so anything else is a seed that
// scripts/seed-names.mjs has to name.
{
  const accountNames = new Set(
    getAllInstructions(codama.getRoot()).flatMap((each) => each.accounts.map((account) => account.name)),
  );
  const strays = getAllPdas(codama.getRoot())
    .map((each) => each.name)
    .filter((name) => !accountNames.has(name));
  if (strays.length > 0) {
    throw new Error(
      `the IDL derives one address in two ways, which made the address function(s) ${strays.join(", ")}: ` +
        "give the seed one name in scripts/seed-names.mjs",
    );
  }
}
codama.update(deduplicateIdenticalDefinedTypesVisitor());
codama.update(setFixedAccountSizesVisitor());
codama.update(setInstructionAccountDefaultValuesVisitor(getCommonInstructionAccountDefaultRules()));
codama.update(transformU8ArraysToBytesVisitor());

// The addresses that no instruction names among its accounts
// (scripts/unlisted-addresses.mjs): each is a prefix that the IDL has as a
// constant, then the addresses it derives from.
const unlisted = UNLISTED_ADDRESSES.map(({ account, prefix, seeds }) => {
  const constant = idl.constants?.find((each) => each.name === prefix);
  if (constant?.type !== "bytes") {
    throw new Error(
      `scripts/unlisted-addresses.mjs derives ${account} from ${prefix}, ` +
        "but the IDL has no seed prefix of that name among its constants",
    );
  }
  if (getAllPdas(codama.getRoot()).some((each) => each.name === camelCase(account))) {
    throw new Error(
      `scripts/unlisted-addresses.mjs lists ${account}, which an instruction names by now: ` +
        "the IDL derives its address, so take it off the list",
    );
  }
  const bytes = Uint8Array.from(JSON.parse(constant.value));
  const hex = Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
  return {
    name: camelCase(account),
    seeds: [
      constantPdaSeedNodeFromBytes("base16", hex),
      ...seeds.map((seed) => variablePdaSeedNode(camelCase(seed), publicKeyTypeNode())),
    ],
  };
});

// With them, the event authority: one of the two accounts every instruction
// that emits an event ends with (docs/events.md, section 1). The IDL names
// both without saying where they are, so a caller would have to pass both
// each time.
codama.update(
  addPdasVisitor({
    [idl.metadata.name]: [
      {
        name: "eventAuthority",
        seeds: [constantPdaSeedNodeFromString("utf8", "__event_authority")],
      },
      ...unlisted,
    ],
  }),
);
codama.update(
  setInstructionAccountDefaultValuesVisitor([
    { account: "eventAuthority", defaultValue: pdaValueNode("eventAuthority") },
    { account: "program", defaultValue: programIdValueNode() },
  ]),
);

// An account at the address that one of the instruction's arguments names,
// which the IDL doesn't say either (scripts/argument-accounts.mjs).
for (const { instruction, account, argument } of ARGUMENT_ACCOUNTS) {
  const found = idl.instructions.find((each) => each.name === instruction);
  if (
    !found?.accounts.some((each) => each.name === account) ||
    !found.args.some((each) => each.name === argument && each.type === "pubkey")
  ) {
    throw new Error(
      `scripts/argument-accounts.mjs places ${instruction}'s ${account} at ${argument}, ` +
        "but the IDL has no such account, or no such address among the arguments",
    );
  }
}
codama.update(
  setInstructionAccountDefaultValuesVisitor(
    ARGUMENT_ACCOUNTS.map(({ instruction, account, argument }) => ({
      instruction,
      account,
      defaultValue: argumentValueNode(argument),
    })),
  ),
);

await codama.accept(
  renderVisitor(packageDir, {
    deleteFolderBeforeRendering: true,
    // Node resolves `./x.js`, not `./x`: the package is plain ES modules.
    importExtension: "js",
    // package.json is written by hand.
    syncPackageJson: false,
  }),
);

writeFileSync(
  join(packageDir, "src", "release.ts"),
  [
    "// Generated by scripts/generate.mjs from idls/raffles.json.",
    "",
    "/** The release this client belongs to: its tag without the `v`. */",
    `export const VERSION = ${JSON.stringify(version)};`,
    "",
  ].join("\n"),
);

mkdirSync(join(packageDir, "idl"), { recursive: true });
copyFileSync(idlPath, join(packageDir, "idl", "raffles.json"));

console.log(`Generated the client of raffles ${version} (${idl.address}).`);
