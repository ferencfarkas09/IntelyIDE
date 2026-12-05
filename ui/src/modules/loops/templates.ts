// The three built-in loops, as the engine ships them (`crates/loops/tests/fixtures/*.json`). Used by the browser mock and as the offline
// list; the app asks `loops_templates`. `loops.contract.test.ts` fails when this file and the fixtures differ.
import type { LoopDef } from "./types";

export const TEMPLATES: LoopDef[] = [
  {
    "schema": 1,
    "id": "build-and-review",
    "name": "Build and review",
    "description": "Build a change, run the tests, have a second agent review it, then ask for your sign-off.",
    "inputs": [
      {
        "id": "task",
        "label": "What should be built?",
        "required": true,
        "maxChars": 4000
      }
    ],
    "approval": "edit",
    "budget": {
      "maxTokens": 600000,
      "maxSeconds": 5400
    },
    "nodes": [
      {
        "id": "build",
        "title": "Build",
        "layout": {
          "x": 0,
          "y": 0
        },
        "spec": {
          "type": "agent",
          "prompt": "Implement the task below in the repository. Keep the change small and add tests.\n\nTask:\n{{inputs.task}}",
          "role": "coder",
          "provider": "claude",
          "model": "claude-sonnet-5-5",
          "place": {
            "kind": "local"
          },
          "timeoutSecs": 900,
          "tokenBudget": 200000,
          "writes": [
            "src",
            "tests"
          ]
        }
      },
      {
        "id": "tests",
        "title": "Run tests",
        "layout": {
          "x": 260,
          "y": 0
        },
        "spec": {
          "type": "script",
          "argv": [
            "cargo",
            "test",
            "--workspace"
          ],
          "env": [],
          "timeoutSecs": 900,
          "writes": []
        }
      },
      {
        "id": "review",
        "title": "Review",
        "layout": {
          "x": 520,
          "y": 0
        },
        "spec": {
          "type": "agent",
          "prompt": "Review the change another agent made for this task. Say what is wrong, or that it is good.\n\nTask:\n{{inputs.task}}\n\nWhat the builder reported:\n{{steps.build.summary}}\n\nTest output:\n{{steps.tests.summary}}",
          "role": "reviewer",
          "provider": "claude",
          "model": "claude-sonnet-5-5",
          "place": {
            "kind": "local"
          },
          "timeoutSecs": 900,
          "tokenBudget": 200000,
          "writes": [],
          "approval": "readOnly"
        }
      },
      {
        "id": "signoff",
        "title": "Your sign-off",
        "layout": {
          "x": 780,
          "y": 0
        },
        "spec": {
          "type": "humanGate",
          "message": "Read the review and the test result. Approve to offer the change for delivery."
        }
      },
      {
        "id": "ship",
        "title": "Deliver",
        "layout": {
          "x": 1040,
          "y": 0
        },
        "spec": {
          "type": "deliver",
          "title": "Offer the change",
          "from": "build"
        }
      }
    ],
    "edges": [
      {
        "id": "e1",
        "from": "build",
        "to": "tests",
        "kind": "success"
      },
      {
        "id": "e2",
        "from": "tests",
        "to": "review",
        "kind": "success"
      },
      {
        "id": "e3",
        "from": "review",
        "to": "signoff",
        "kind": "success"
      },
      {
        "id": "e4",
        "from": "signoff",
        "to": "ship",
        "kind": "approved"
      },
      {
        "id": "r1",
        "from": "tests",
        "to": "build",
        "kind": "return",
        "maxAttempts": 3
      },
      {
        "id": "r2",
        "from": "review",
        "to": "build",
        "kind": "return",
        "maxAttempts": 2
      },
      {
        "id": "r3",
        "from": "signoff",
        "to": "build",
        "kind": "return",
        "maxAttempts": 1
      }
    ]
  },
  {
    "schema": 1,
    "id": "bugfix-with-repro",
    "name": "Bugfix with repro",
    "description": "Write a failing test for a bug report, fix the bug, prove the test passes, then ask for your sign-off.",
    "inputs": [
      {
        "id": "report",
        "label": "Bug report",
        "required": true,
        "maxChars": 8000
      }
    ],
    "approval": "edit",
    "budget": {
      "maxTokens": 800000,
      "maxSeconds": 7200
    },
    "nodes": [
      {
        "id": "repro",
        "title": "Write the repro",
        "layout": {
          "x": 0,
          "y": 0
        },
        "spec": {
          "type": "agent",
          "prompt": "Write one automated test that fails because of the bug described below. Do not fix the bug.\n\nBug report:\n{{inputs.report}}",
          "role": "coder",
          "provider": "claude",
          "model": "claude-sonnet-5-5",
          "place": {
            "kind": "local"
          },
          "timeoutSecs": 900,
          "tokenBudget": 200000,
          "writes": [
            "tests"
          ]
        }
      },
      {
        "id": "run-repro",
        "title": "Run the repro",
        "layout": {
          "x": 260,
          "y": 0
        },
        "spec": {
          "type": "script",
          "argv": [
            "cargo",
            "test",
            "--workspace",
            "repro"
          ],
          "env": [],
          "timeoutSecs": 900,
          "writes": []
        }
      },
      {
        "id": "not-reproduced",
        "title": "Bug not reproduced",
        "layout": {
          "x": 520,
          "y": -140
        },
        "spec": {
          "type": "humanGate",
          "message": "The new test passes, so it may not reproduce the bug. Approve to go on and fix it anyway, or reject to have a better test written."
        }
      },
      {
        "id": "fix",
        "title": "Fix the bug",
        "layout": {
          "x": 520,
          "y": 0
        },
        "spec": {
          "type": "agent",
          "prompt": "Fix the bug so the new test passes without breaking other tests.\n\nBug report:\n{{inputs.report}}\n\nHow the repro failed:\n{{steps.run-repro.summary}}",
          "role": "coder",
          "provider": "claude",
          "model": "claude-sonnet-5-5",
          "place": {
            "kind": "local"
          },
          "timeoutSecs": 900,
          "tokenBudget": 200000,
          "writes": [
            "src"
          ]
        }
      },
      {
        "id": "verify",
        "title": "Run all tests",
        "layout": {
          "x": 780,
          "y": 0
        },
        "spec": {
          "type": "script",
          "argv": [
            "cargo",
            "test",
            "--workspace"
          ],
          "env": [],
          "timeoutSecs": 900,
          "writes": []
        }
      },
      {
        "id": "signoff",
        "title": "Your sign-off",
        "layout": {
          "x": 1040,
          "y": 0
        },
        "spec": {
          "type": "humanGate",
          "message": "The repro now passes and the suite is green. Approve to offer the fix."
        }
      },
      {
        "id": "ship",
        "title": "Deliver",
        "layout": {
          "x": 1300,
          "y": 0
        },
        "spec": {
          "type": "deliver",
          "title": "Offer the fix",
          "from": "fix"
        }
      }
    ],
    "edges": [
      {
        "id": "e1",
        "from": "repro",
        "to": "run-repro",
        "kind": "success"
      },
      {
        "id": "e2",
        "from": "run-repro",
        "to": "fix",
        "kind": "failure"
      },
      {
        "id": "e3",
        "from": "run-repro",
        "to": "not-reproduced",
        "kind": "success"
      },
      {
        "id": "e7",
        "from": "not-reproduced",
        "to": "fix",
        "kind": "approved"
      },
      {
        "id": "e4",
        "from": "fix",
        "to": "verify",
        "kind": "success"
      },
      {
        "id": "e5",
        "from": "verify",
        "to": "signoff",
        "kind": "success"
      },
      {
        "id": "e6",
        "from": "signoff",
        "to": "ship",
        "kind": "approved"
      },
      {
        "id": "r1",
        "from": "verify",
        "to": "fix",
        "kind": "return",
        "maxAttempts": 3
      },
      {
        "id": "r2",
        "from": "signoff",
        "to": "fix",
        "kind": "return",
        "maxAttempts": 1
      },
      {
        "id": "r3",
        "from": "not-reproduced",
        "to": "repro",
        "kind": "return",
        "maxAttempts": 2
      }
    ]
  },
  {
    "schema": 1,
    "id": "docs-update",
    "name": "Docs update",
    "description": "Find what changed, update the documentation and the changelog in parallel, check the links, then ask for your sign-off.",
    "inputs": [
      {
        "id": "topic",
        "label": "What changed?",
        "required": true,
        "maxChars": 2000
      }
    ],
    "approval": "edit",
    "budget": {
      "maxTokens": 400000,
      "maxSeconds": 3600
    },
    "nodes": [
      {
        "id": "scan",
        "title": "Find what changed",
        "layout": {
          "x": 0,
          "y": 0
        },
        "spec": {
          "type": "agent",
          "prompt": "List the pages of docs/ and the entries of CHANGELOG.md that the change below affects.\n\nChange:\n{{inputs.topic}}",
          "role": "coder",
          "provider": "claude",
          "model": "claude-sonnet-5-5",
          "place": {
            "kind": "local"
          },
          "timeoutSecs": 900,
          "tokenBudget": 200000,
          "writes": [],
          "approval": "readOnly"
        }
      },
      {
        "id": "write-docs",
        "title": "Update the docs",
        "layout": {
          "x": 260,
          "y": -90
        },
        "spec": {
          "type": "agent",
          "prompt": "Update the documentation pages for the change. Use the scan result.\n\nChange:\n{{inputs.topic}}\n\nScan:\n{{steps.scan.summary}}",
          "role": "writer",
          "provider": "claude",
          "model": "claude-sonnet-5-5",
          "place": {
            "kind": "local"
          },
          "timeoutSecs": 900,
          "tokenBudget": 200000,
          "writes": [
            "docs"
          ]
        }
      },
      {
        "id": "write-changelog",
        "title": "Update the changelog",
        "layout": {
          "x": 260,
          "y": 90
        },
        "spec": {
          "type": "agent",
          "prompt": "Add one line to the Unreleased section of the changelog for the change.\n\nChange:\n{{inputs.topic}}",
          "role": "writer",
          "provider": "claude",
          "model": "claude-sonnet-5-5",
          "place": {
            "kind": "local"
          },
          "timeoutSecs": 900,
          "tokenBudget": 200000,
          "writes": [
            "CHANGELOG.md"
          ]
        }
      },
      {
        "id": "merge",
        "title": "Both done",
        "layout": {
          "x": 520,
          "y": 0
        },
        "spec": {
          "type": "join",
          "mode": "all"
        }
      },
      {
        "id": "check-links",
        "title": "Check the docs",
        "layout": {
          "x": 780,
          "y": 0
        },
        "spec": {
          "type": "script",
          "argv": [
            "node",
            "scripts/release/check-docs.mjs"
          ],
          "env": [],
          "timeoutSecs": 900,
          "writes": []
        }
      },
      {
        "id": "signoff",
        "title": "Your sign-off",
        "layout": {
          "x": 1040,
          "y": 0
        },
        "spec": {
          "type": "humanGate",
          "message": "Read the updated pages and the changelog line. Approve to offer them."
        }
      },
      {
        "id": "ship",
        "title": "Deliver",
        "layout": {
          "x": 1300,
          "y": 0
        },
        "spec": {
          "type": "deliver",
          "title": "Offer the documentation change",
          "from": "write-docs"
        }
      }
    ],
    "edges": [
      {
        "id": "e1",
        "from": "scan",
        "to": "write-docs",
        "kind": "success"
      },
      {
        "id": "e2",
        "from": "scan",
        "to": "write-changelog",
        "kind": "success"
      },
      {
        "id": "e3",
        "from": "write-docs",
        "to": "merge",
        "kind": "success"
      },
      {
        "id": "e4",
        "from": "write-changelog",
        "to": "merge",
        "kind": "success"
      },
      {
        "id": "e5",
        "from": "merge",
        "to": "check-links",
        "kind": "success"
      },
      {
        "id": "e6",
        "from": "check-links",
        "to": "signoff",
        "kind": "success"
      },
      {
        "id": "e7",
        "from": "signoff",
        "to": "ship",
        "kind": "approved"
      },
      {
        "id": "r1",
        "from": "check-links",
        "to": "scan",
        "kind": "return",
        "maxAttempts": 2
      },
      {
        "id": "r2",
        "from": "signoff",
        "to": "scan",
        "kind": "return",
        "maxAttempts": 1
      }
    ]
  },
] as LoopDef[];
