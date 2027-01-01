import { configure } from "@solidjs/testing-library";

// findBy* and waitFor give up after one second by default. With hundreds of test files side by side on a busy computer a card can
// take longer to appear, so the wait follows the suite's own limit (testTimeout in vite.config.ts) instead of the clock of one test.
configure({ asyncUtilTimeout: 15_000 });
