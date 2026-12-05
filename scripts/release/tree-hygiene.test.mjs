import { test } from "node:test";
import assert from "node:assert/strict";
import { checkCase } from "./gates/tree-hygiene.mjs";

const f = (...p) => p.map((path) => ({ path }));

test("clean tree", () => {
  assert.deepEqual(checkCase(f("a/Foo.tsx", "a/foo.css", "a/foo.test.ts", "b/Foo.ts")), []);
});
test("same stem with other casing", () => {
  assert.equal(checkCase(f("ui/Minimap.tsx", "ui/minimap.ts")).length, 1);
});
test("same stem same casing is not a case collision", () => {
  assert.deepEqual(checkCase(f("m/catalog.json", "m/catalog.ts")), []);
});
test("paths equal ignoring case", () => {
  assert.equal(checkCase(f("a/README.md", "a/readme.md")).length, 1);
});
test("file vs directory", () => {
  assert.equal(checkCase(f("a/Foo", "a/foo/x.ts")).length, 1);
});
