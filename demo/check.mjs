// Smoke test for the wasm build: `node demo/check.mjs`
import assert from "node:assert";
import { readFileSync } from "node:fs";

const wasm = readFileSync(new URL("public/arf.wasm", import.meta.url));
const { instance: { exports: x } } = await WebAssembly.instantiate(wasm);
function format(config, src) {
  const b = new TextEncoder().encode(config + "\n" + src), p = x.alloc(b.length);
  new Uint8Array(x.memory.buffer, p, b.length).set(b);
  const r = x.format(p, b.length);
  x.dealloc(p, b.length);
  const at = Number(r & 0xffffffffn), len = Number(r >> 32n);
  const o = new Uint8Array(x.memory.buffer, at, len).slice();
  x.dealloc(at, len);
  return [o[0], new TextDecoder().decode(o.subarray(1))];
}
assert.deepEqual(format("", "fn main(){let x=1;foo(x,2)}"), [0, "fn main() {\n    let x = 1;\n    foo(x, 2)\n}\n"]);
assert.equal(format("", "fn main({")[0], 1);
// nesting that is too deep is returned as an error instead of crashing
const deep = "fn f() { " + "g(".repeat(10000) + ")".repeat(10000) + " }";
assert.equal(format("", deep)[0], 1);
console.log("ok");
