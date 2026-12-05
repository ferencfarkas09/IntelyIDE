// The loop designer canvas (Loops 2). Self-contained: the host passes a LoopDef (and optionally a validation report and a
// run) and receives every edit through `onChange`. See docs/loops.md, "The designer".
export { LoopCanvas, type InspectorContext, type LoopCanvasProps } from "./LoopCanvas";
export { Inspector } from "./Inspector";
export { createCanvasStore, type CanvasOptions, type CanvasStore } from "./store";
export { Palette, type TemplateItem } from "./Palette";
export { buildIssueMap, issueTargets, issueText, type IssueMap } from "./issues";
export { buildOverlay, type RunOverlay } from "./overlay";
export { resolvePositions, autoLayout } from "./layout";
export { canConnect, legalKinds, legalTargets, whyNot } from "./rules";
export * as demo from "./demo";
