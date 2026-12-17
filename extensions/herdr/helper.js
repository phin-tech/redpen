// Running Red Pen's helper. A `helper.json` file beside this one ({"bin": …, "data": …}) points the mod at a
// built helper and a copy of the data, to try it out.
import { exec, home, readTextFile, notify } from "herdr";

const APPS = ["/Applications/Red Pen.app"];

async function override() {
  const text = await readTextFile(`${home()}/.config/herdr-app/mods/redpen/helper.json`);
  return text ? JSON.parse(text) : null;
}

export async function dataFolder() {
  return (await override())?.data ?? `${home()}/.config/redpen`;
}

async function commands() {
  const own = await override();
  if (own) return [["/usr/bin/env", [`REDPEN_DATA=${own.data}`, own.bin]]];
  return APPS.map((app) => [`${app}/Contents/Helpers/redpen`, []]);
}

export async function redpen(args, cwd) {
  for (const [bin, first] of await commands()) {
    let result;
    try {
      result = await exec(bin, [...first, ...args], cwd ? { cwd } : {});
    } catch {
      continue;
    }
    if (result.code !== 0) {
      const why = result.stderr.trim() || `redpen ${args[0]} failed`;
      throw new Error(args[0] === "pane" && why.startsWith("Usage: redpen <command>") ? "Update Red Pen: this needs a newer version." : why);
    }
    return result.stdout;
  }
  throw new Error("Red Pen isn't in /Applications");
}

// The helper as a shell command, for an agent to run.
export async function shellCommand() {
  const quote = (s) => `'${s.replaceAll("'", `'\\''`)}'`;
  const own = await override();
  if (own) return `/usr/bin/env REDPEN_DATA=${quote(own.data)} ${quote(own.bin)}`;
  return quote(`${APPS[0]}/Contents/Helpers/redpen`);
}

// Where clones are looked for, as Red Pen does when its settings name no folders.
const USUAL = ["src", "Developer", "Projects", "code"];
const PASSED_OVER = ["node_modules", "target", "build", "dist", "vendor", "Library"];

// The address of every remote of every clone, for `clonesOf`.
export async function remotes() {
  const skip = PASSED_OVER.flatMap((n) => ["-name", n, "-o"]);
  const { stdout } = await exec("/usr/bin/find", [...USUAL.map((f) => `${home()}/${f}`), "-maxdepth", "6",
    "(", ...skip, "(", "-name", ".*", "!", "-name", ".git", ")", ")", "-prune", "-o", "-path", "*/.git/config", "-exec",
    "/usr/bin/awk", '/^\\[/{r=/^\\[remote /} r&&/^[ \\t]*url *=/{print FILENAME "\\t" $0}', "{}", "+"]);
  return stdout;
}

export function failed(error) {
  notify({ title: "Red Pen", body: String(error?.message ?? error), level: "error" });
}
