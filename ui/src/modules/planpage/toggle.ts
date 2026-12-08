// "Plan view: Page / Plain card" (`extras.planPage`, default Page). Mirrored in localStorage so the transcript reads it
// synchronously; settings.json (namespace "extras") is the durable copy.
import { createExtraToggle } from "../../platform/extraToggle";

const toggle = createExtraToggle("intely.extra.planPage", "planPage", true);
export const planPageEnabled = toggle.on;
export const setPlanPageEnabled = toggle.set;
export const syncPlanPageEnabled = toggle.sync;
