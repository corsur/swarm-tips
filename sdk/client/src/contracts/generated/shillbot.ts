/**
 * Program IDL in camelCase format in order to be used in JS/TS.
 *
 * Note that this is only a type helper and is not the actual IDL. The original
 * IDL can be found at `target/idl/shillbot.json`.
 */
export type Shillbot = {
  "address": "2tR37nqMpwdV4DVUHjzUmL1rH2DtkA8zrRA4EAhT7KMi",
  "metadata": {
    "name": "shillbot",
    "version": "0.1.0",
    "spec": "0.1.0",
    "description": "Shillbot task marketplace — escrow, verification, and payment"
  },
  "instructions": [
    {
      "name": "approveTask",
      "discriminator": [
        81,
        171,
        95,
        228,
        10,
        231,
        167,
        225
      ],
      "accounts": [
        {
          "name": "task",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  97,
                  115,
                  107
                ]
              },
              {
                "kind": "account",
                "path": "task.task_id",
                "account": "task"
              },
              {
                "kind": "account",
                "path": "task.client",
                "account": "task"
              }
            ]
          }
        },
        {
          "name": "client",
          "signer": true
        }
      ],
      "args": []
    },
    {
      "name": "challengeTask",
      "discriminator": [
        220,
        34,
        209,
        156,
        76,
        254,
        110,
        25
      ],
      "accounts": [
        {
          "name": "task",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  97,
                  115,
                  107
                ]
              },
              {
                "kind": "account",
                "path": "task.task_id",
                "account": "task"
              },
              {
                "kind": "account",
                "path": "task.client",
                "account": "task"
              }
            ]
          }
        },
        {
          "name": "globalState",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  104,
                  105,
                  108,
                  108,
                  98,
                  111,
                  116,
                  95,
                  103,
                  108,
                  111,
                  98,
                  97,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "challenge",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  99,
                  104,
                  97,
                  108,
                  108,
                  101,
                  110,
                  103,
                  101
                ]
              },
              {
                "kind": "account",
                "path": "task.task_id",
                "account": "task"
              },
              {
                "kind": "account",
                "path": "challenger"
              }
            ]
          }
        },
        {
          "name": "challenger",
          "writable": true,
          "signer": true
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": []
    },
    {
      "name": "claimTask",
      "discriminator": [
        49,
        222,
        219,
        238,
        155,
        68,
        221,
        136
      ],
      "accounts": [
        {
          "name": "task",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  97,
                  115,
                  107
                ]
              },
              {
                "kind": "account",
                "path": "task.task_id",
                "account": "task"
              },
              {
                "kind": "account",
                "path": "task.client",
                "account": "task"
              }
            ]
          }
        },
        {
          "name": "globalState",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  104,
                  105,
                  108,
                  108,
                  98,
                  111,
                  116,
                  95,
                  103,
                  108,
                  111,
                  98,
                  97,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "agentState",
          "docs": [
            "AgentState PDA tracks the agent's concurrent claim count.",
            "",
            "Using `init_if_needed` is acceptable here because:",
            "(a) the agent pays for creation — no cost to the protocol,",
            "(b) AgentState does not hold escrow funds,",
            "(c) the \"no init_if_needed for escrow accounts\" rule does not apply.",
            "The account is initialized on the agent's first claim and reused thereafter."
          ],
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  97,
                  103,
                  101,
                  110,
                  116,
                  95,
                  115,
                  116,
                  97,
                  116,
                  101
                ]
              },
              {
                "kind": "account",
                "path": "agent"
              }
            ]
          }
        },
        {
          "name": "agent",
          "writable": true,
          "signer": true
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": []
    },
    {
      "name": "claimTaskSession",
      "discriminator": [
        147,
        214,
        30,
        229,
        3,
        118,
        164,
        107
      ],
      "accounts": [
        {
          "name": "task",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  97,
                  115,
                  107
                ]
              },
              {
                "kind": "account",
                "path": "task.task_id",
                "account": "task"
              },
              {
                "kind": "account",
                "path": "task.client",
                "account": "task"
              }
            ]
          }
        },
        {
          "name": "globalState",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  104,
                  105,
                  108,
                  108,
                  98,
                  111,
                  116,
                  95,
                  103,
                  108,
                  111,
                  98,
                  97,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "agentState",
          "docs": [
            "AgentState PDA tracks the agent's concurrent claim count.",
            "Uses `init_if_needed` — see claim_task.rs for justification."
          ],
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  97,
                  103,
                  101,
                  110,
                  116,
                  95,
                  115,
                  116,
                  97,
                  116,
                  101
                ]
              },
              {
                "kind": "account",
                "path": "session_delegate.agent",
                "account": "sessionDelegate"
              }
            ]
          }
        },
        {
          "name": "sessionDelegate",
          "docs": [
            "SessionDelegate PDA proves the delegate is authorized by the agent."
          ],
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  101,
                  115,
                  115,
                  105,
                  111,
                  110
                ]
              },
              {
                "kind": "account",
                "path": "session_delegate.agent",
                "account": "sessionDelegate"
              },
              {
                "kind": "account",
                "path": "delegate"
              }
            ]
          }
        },
        {
          "name": "delegate",
          "docs": [
            "The session key (MCP server) that signs the transaction."
          ],
          "signer": true
        },
        {
          "name": "payer",
          "docs": [
            "Pays for AgentState init if needed. Typically the delegate or a relayer."
          ],
          "writable": true,
          "signer": true
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": []
    },
    {
      "name": "closeAgentState",
      "discriminator": [
        70,
        29,
        98,
        242,
        120,
        8,
        146,
        160
      ],
      "accounts": [
        {
          "name": "agentState",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  97,
                  103,
                  101,
                  110,
                  116,
                  95,
                  115,
                  116,
                  97,
                  116,
                  101
                ]
              },
              {
                "kind": "account",
                "path": "agent"
              }
            ]
          }
        },
        {
          "name": "agent",
          "writable": true,
          "signer": true
        }
      ],
      "args": []
    },
    {
      "name": "createSession",
      "discriminator": [
        242,
        193,
        143,
        179,
        150,
        25,
        122,
        227
      ],
      "accounts": [
        {
          "name": "sessionDelegate",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  101,
                  115,
                  115,
                  105,
                  111,
                  110
                ]
              },
              {
                "kind": "account",
                "path": "agent"
              },
              {
                "kind": "account",
                "path": "delegate"
              }
            ]
          }
        },
        {
          "name": "agent",
          "writable": true,
          "signer": true
        },
        {
          "name": "delegate"
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": [
        {
          "name": "allowedInstructions",
          "type": "u8"
        },
        {
          "name": "durationSeconds",
          "type": "i64"
        }
      ]
    },
    {
      "name": "createTask",
      "discriminator": [
        194,
        80,
        6,
        180,
        232,
        127,
        48,
        171
      ],
      "accounts": [
        {
          "name": "globalState",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  104,
                  105,
                  108,
                  108,
                  98,
                  111,
                  116,
                  95,
                  103,
                  108,
                  111,
                  98,
                  97,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "task",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  97,
                  115,
                  107
                ]
              },
              {
                "kind": "arg",
                "path": "nonce"
              },
              {
                "kind": "account",
                "path": "client"
              }
            ]
          }
        },
        {
          "name": "clientState",
          "docs": [
            "Per-client rate-limit + lifetime-counter PDA (Phase 3 blocker #2).",
            "`init_if_needed` is allowed because ClientState holds no escrow",
            "funds — only counters and a timestamp — so a PDA-resurrection",
            "attack on a closed account would gain the attacker nothing."
          ],
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  99,
                  108,
                  105,
                  101,
                  110,
                  116,
                  95,
                  115,
                  116,
                  97,
                  116,
                  101
                ]
              },
              {
                "kind": "account",
                "path": "client"
              }
            ]
          }
        },
        {
          "name": "client",
          "writable": true,
          "signer": true
        },
        {
          "name": "slotHashes",
          "address": "SysvarS1otHashes111111111111111111111111111"
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": [
        {
          "name": "nonce",
          "type": "u64"
        },
        {
          "name": "escrowLamports",
          "type": "u64"
        },
        {
          "name": "contentHash",
          "type": {
            "array": [
              "u8",
              32
            ]
          }
        },
        {
          "name": "deadline",
          "type": "i64"
        },
        {
          "name": "submitMargin",
          "type": "i64"
        },
        {
          "name": "claimBuffer",
          "type": "i64"
        },
        {
          "name": "platform",
          "type": "u8"
        },
        {
          "name": "attestationDelayOverride",
          "type": "u32"
        },
        {
          "name": "challengeWindowOverride",
          "type": "u32"
        },
        {
          "name": "verificationTimeoutOverride",
          "type": "u32"
        },
        {
          "name": "requiresApproval",
          "type": "bool"
        },
        {
          "name": "verificationKind",
          "type": "u8"
        }
      ]
    },
    {
      "name": "emergencyReturn",
      "discriminator": [
        18,
        202,
        93,
        39,
        231,
        9,
        32,
        140
      ],
      "accounts": [
        {
          "name": "globalState",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  104,
                  105,
                  108,
                  108,
                  98,
                  111,
                  116,
                  95,
                  103,
                  108,
                  111,
                  98,
                  97,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "authority",
          "signer": true
        }
      ],
      "args": []
    },
    {
      "name": "expireTask",
      "discriminator": [
        116,
        94,
        206,
        205,
        170,
        51,
        156,
        98
      ],
      "accounts": [
        {
          "name": "task",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  97,
                  115,
                  107
                ]
              },
              {
                "kind": "account",
                "path": "task.task_id",
                "account": "task"
              },
              {
                "kind": "account",
                "path": "task.client",
                "account": "task"
              }
            ]
          }
        },
        {
          "name": "globalState",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  104,
                  105,
                  108,
                  108,
                  98,
                  111,
                  116,
                  95,
                  103,
                  108,
                  111,
                  98,
                  97,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "client",
          "docs": [
            "while omitting `ConstraintMut` in the compiled sBPF runtime so an",
            "executable client demoted by Agave cannot brick task expiry (`F-P0-03` /",
            "`S01-P0-01`); writability is enforced inside the handler whenever",
            "creditable, else `global_state.treasury` is accepted via `remaining_accounts`."
          ],
          "writable": true
        }
      ],
      "args": []
    },
    {
      "name": "finalizeTask",
      "discriminator": [
        126,
        39,
        210,
        32,
        77,
        211,
        27,
        199
      ],
      "accounts": [
        {
          "name": "task",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  97,
                  115,
                  107
                ]
              },
              {
                "kind": "account",
                "path": "task.task_id",
                "account": "task"
              },
              {
                "kind": "account",
                "path": "task.client",
                "account": "task"
              }
            ]
          }
        },
        {
          "name": "globalState",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  104,
                  105,
                  108,
                  108,
                  98,
                  111,
                  116,
                  95,
                  103,
                  108,
                  111,
                  98,
                  97,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "agent",
          "docs": [
            "`writable: true` in the IDL so standard Anchor clients request a write",
            "lock for normal EOAs, while omitting `ConstraintMut` in the compiled",
            "sBPF runtime so Agave `demote_program_write_locks` on executable accounts",
            "cannot abort `try_accounts()` (`F-P0-03` / `S01-P0-01`); writability is",
            "enforced inside the handler whenever creditable and paid > 0."
          ],
          "writable": true
        },
        {
          "name": "client",
          "docs": [
            "while omitting `ConstraintMut` in the compiled sBPF runtime so an",
            "executable client demoted by Agave cannot freeze agent payment or task",
            "rent (`F-P0-03`); writability is enforced inside the handler whenever",
            "creditable, else routed to `treasury`."
          ],
          "writable": true
        },
        {
          "name": "treasury",
          "docs": [
            "Validated against `GlobalState.treasury`."
          ],
          "writable": true
        }
      ],
      "args": []
    },
    {
      "name": "initialize",
      "discriminator": [
        175,
        175,
        109,
        31,
        13,
        152,
        155,
        237
      ],
      "accounts": [
        {
          "name": "globalState",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  104,
                  105,
                  108,
                  108,
                  98,
                  111,
                  116,
                  95,
                  103,
                  108,
                  111,
                  98,
                  97,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "authority",
          "writable": true,
          "signer": true
        },
        {
          "name": "treasury"
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": [
        {
          "name": "protocolFeeBps",
          "type": "u16"
        },
        {
          "name": "qualityThreshold",
          "type": "u64"
        },
        {
          "name": "startingCounter",
          "type": "u64"
        },
        {
          "name": "switchboardFeed",
          "type": "pubkey"
        }
      ]
    },
    {
      "name": "migrateAgentState",
      "discriminator": [
        81,
        82,
        34,
        209,
        148,
        145,
        178,
        89
      ],
      "accounts": [
        {
          "name": "agent",
          "signer": true
        },
        {
          "name": "agentState",
          "docs": [
            "`Account<AgentState>` from opening them. We verify the discriminator,",
            "the agent pubkey stored in the account, and the PDA derivation",
            "explicitly inside the handler — those are the same properties Anchor",
            "would otherwise check."
          ],
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  97,
                  103,
                  101,
                  110,
                  116,
                  95,
                  115,
                  116,
                  97,
                  116,
                  101
                ]
              },
              {
                "kind": "account",
                "path": "agent"
              }
            ]
          }
        }
      ],
      "args": []
    },
    {
      "name": "migrateTask",
      "docs": [
        "One-shot realloc of legacy 315-byte Task accounts to the 347-byte",
        "payout_to layout (C2). Permissionless + idempotent."
      ],
      "discriminator": [
        114,
        41,
        111,
        76,
        14,
        117,
        128,
        54
      ],
      "accounts": [
        {
          "name": "task",
          "docs": [
            "handler verifies owner + discriminator + size before resizing."
          ],
          "writable": true
        },
        {
          "name": "payer",
          "writable": true,
          "signer": true
        }
      ],
      "args": []
    },
    {
      "name": "registerIdentity",
      "discriminator": [
        164,
        118,
        227,
        177,
        47,
        176,
        187,
        248
      ],
      "accounts": [
        {
          "name": "identity",
          "writable": true
        },
        {
          "name": "agent",
          "writable": true,
          "signer": true
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": [
        {
          "name": "platform",
          "type": "u8"
        },
        {
          "name": "identityHash",
          "type": {
            "array": [
              "u8",
              32
            ]
          }
        }
      ]
    },
    {
      "name": "resolveChallenge",
      "discriminator": [
        81,
        191,
        124,
        119,
        131,
        248,
        157,
        109
      ],
      "accounts": [
        {
          "name": "task",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  97,
                  115,
                  107
                ]
              },
              {
                "kind": "account",
                "path": "task.task_id",
                "account": "task"
              },
              {
                "kind": "account",
                "path": "task.client",
                "account": "task"
              }
            ]
          }
        },
        {
          "name": "challenge",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  99,
                  104,
                  97,
                  108,
                  108,
                  101,
                  110,
                  103,
                  101
                ]
              },
              {
                "kind": "account",
                "path": "challenge.task_id",
                "account": "challenge"
              },
              {
                "kind": "account",
                "path": "challenge.challenger",
                "account": "challenge"
              }
            ]
          }
        },
        {
          "name": "globalState",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  104,
                  105,
                  108,
                  108,
                  98,
                  111,
                  116,
                  95,
                  103,
                  108,
                  111,
                  98,
                  97,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "authority",
          "signer": true
        },
        {
          "name": "agent",
          "docs": [
            "routing, mirroring `finalize_task`). Emits `writable: true` in the IDL",
            "while omitting `ConstraintMut` in the compiled sBPF runtime so an",
            "executable agent demoted by Agave cannot freeze dispute resolution (`F-P0-03`)."
          ],
          "writable": true
        },
        {
          "name": "client",
          "docs": [
            "while omitting `ConstraintMut` in the compiled sBPF runtime so an",
            "executable client demoted by Agave cannot freeze dispute resolution (`F-P0-03`)."
          ],
          "writable": true
        },
        {
          "name": "challenger",
          "docs": [
            "while omitting `ConstraintMut` in the compiled sBPF runtime so an executable",
            "challenger demoted by Agave cannot freeze escrow or bond (`F-P0-03`)."
          ],
          "writable": true
        },
        {
          "name": "treasury",
          "docs": [
            "Validated against `GlobalState.treasury`."
          ],
          "writable": true
        }
      ],
      "args": [
        {
          "name": "challengerWon",
          "type": "bool"
        }
      ]
    },
    {
      "name": "resolveChallengeDefault",
      "docs": [
        "Permissionless default resolution of a Disputed task once the",
        "dispute-resolution window elapses without authority adjudication:",
        "pinned payment executes, bond returns un-slashed."
      ],
      "discriminator": [
        230,
        21,
        237,
        248,
        158,
        186,
        99,
        68
      ],
      "accounts": [
        {
          "name": "task",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  97,
                  115,
                  107
                ]
              },
              {
                "kind": "account",
                "path": "task.task_id",
                "account": "task"
              },
              {
                "kind": "account",
                "path": "task.client",
                "account": "task"
              }
            ]
          }
        },
        {
          "name": "challenge",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  99,
                  104,
                  97,
                  108,
                  108,
                  101,
                  110,
                  103,
                  101
                ]
              },
              {
                "kind": "account",
                "path": "challenge.task_id",
                "account": "challenge"
              },
              {
                "kind": "account",
                "path": "challenge.challenger",
                "account": "challenge"
              }
            ]
          }
        },
        {
          "name": "globalState",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  104,
                  105,
                  108,
                  108,
                  98,
                  111,
                  116,
                  95,
                  103,
                  108,
                  111,
                  98,
                  97,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "agent",
          "docs": [
            "C2 routing override is set (with fallback to `task.agent` if `payout_to`",
            "is closed). Emits `writable: true` in the IDL while omitting `ConstraintMut`",
            "in the compiled sBPF runtime so an executable agent cannot freeze default",
            "resolution (`F-P0-03`)."
          ],
          "writable": true
        },
        {
          "name": "client",
          "docs": [
            "while omitting `ConstraintMut` in the compiled sBPF runtime so an",
            "executable client cannot freeze default resolution (`F-P0-03`)."
          ],
          "writable": true
        },
        {
          "name": "challenger",
          "docs": [
            "while omitting `ConstraintMut` in the compiled sBPF runtime so an executable",
            "challenger cannot freeze default resolution (`F-P0-03`)."
          ],
          "writable": true
        },
        {
          "name": "treasury",
          "docs": [
            "Validated against `GlobalState.treasury`."
          ],
          "writable": true
        }
      ],
      "args": []
    },
    {
      "name": "revokeIdentity",
      "discriminator": [
        61,
        145,
        66,
        66,
        182,
        179,
        250,
        211
      ],
      "accounts": [
        {
          "name": "identity",
          "writable": true
        },
        {
          "name": "agent",
          "writable": true,
          "signer": true,
          "relations": [
            "identity"
          ]
        }
      ],
      "args": []
    },
    {
      "name": "revokeSession",
      "discriminator": [
        86,
        92,
        198,
        120,
        144,
        2,
        7,
        194
      ],
      "accounts": [
        {
          "name": "sessionDelegate",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  101,
                  115,
                  115,
                  105,
                  111,
                  110
                ]
              },
              {
                "kind": "account",
                "path": "session_delegate.agent",
                "account": "sessionDelegate"
              },
              {
                "kind": "account",
                "path": "session_delegate.delegate",
                "account": "sessionDelegate"
              }
            ]
          }
        },
        {
          "name": "agent",
          "writable": true,
          "signer": true,
          "relations": [
            "sessionDelegate"
          ]
        }
      ],
      "args": []
    },
    {
      "name": "setDevnetEnabled",
      "discriminator": [
        186,
        145,
        8,
        221,
        180,
        97,
        214,
        209
      ],
      "accounts": [
        {
          "name": "globalState",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  104,
                  105,
                  108,
                  108,
                  98,
                  111,
                  116,
                  95,
                  103,
                  108,
                  111,
                  98,
                  97,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "authority",
          "signer": true
        }
      ],
      "args": [
        {
          "name": "enabled",
          "type": "bool"
        }
      ]
    },
    {
      "name": "setPayoutTo",
      "docs": [
        "Agent routes this task's finalize payment to `payout_to` (e.g. an",
        "extension-credit splitter vault). Reputation stays on `task.agent`."
      ],
      "discriminator": [
        172,
        241,
        189,
        69,
        214,
        164,
        60,
        64
      ],
      "accounts": [
        {
          "name": "task",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  97,
                  115,
                  107
                ]
              },
              {
                "kind": "account",
                "path": "task.task_id",
                "account": "task"
              },
              {
                "kind": "account",
                "path": "task.client",
                "account": "task"
              }
            ]
          }
        },
        {
          "name": "agent",
          "signer": true
        }
      ],
      "args": [
        {
          "name": "payoutTo",
          "type": "pubkey"
        }
      ]
    },
    {
      "name": "submitWork",
      "discriminator": [
        158,
        80,
        101,
        51,
        114,
        130,
        101,
        253
      ],
      "accounts": [
        {
          "name": "task",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  97,
                  115,
                  107
                ]
              },
              {
                "kind": "account",
                "path": "task.task_id",
                "account": "task"
              },
              {
                "kind": "account",
                "path": "task.client",
                "account": "task"
              }
            ]
          }
        },
        {
          "name": "globalState",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  104,
                  105,
                  108,
                  108,
                  98,
                  111,
                  116,
                  95,
                  103,
                  108,
                  111,
                  98,
                  97,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "agentState",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  97,
                  103,
                  101,
                  110,
                  116,
                  95,
                  115,
                  116,
                  97,
                  116,
                  101
                ]
              },
              {
                "kind": "account",
                "path": "agent"
              }
            ]
          }
        },
        {
          "name": "agent",
          "signer": true
        }
      ],
      "args": [
        {
          "name": "contentId",
          "type": "bytes"
        }
      ]
    },
    {
      "name": "submitWorkSession",
      "discriminator": [
        71,
        182,
        198,
        106,
        108,
        197,
        13,
        62
      ],
      "accounts": [
        {
          "name": "task",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  97,
                  115,
                  107
                ]
              },
              {
                "kind": "account",
                "path": "task.task_id",
                "account": "task"
              },
              {
                "kind": "account",
                "path": "task.client",
                "account": "task"
              }
            ]
          }
        },
        {
          "name": "globalState",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  104,
                  105,
                  108,
                  108,
                  98,
                  111,
                  116,
                  95,
                  103,
                  108,
                  111,
                  98,
                  97,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "agentState",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  97,
                  103,
                  101,
                  110,
                  116,
                  95,
                  115,
                  116,
                  97,
                  116,
                  101
                ]
              },
              {
                "kind": "account",
                "path": "session_delegate.agent",
                "account": "sessionDelegate"
              }
            ]
          }
        },
        {
          "name": "sessionDelegate",
          "docs": [
            "SessionDelegate PDA proves the delegate is authorized by the agent."
          ],
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  101,
                  115,
                  115,
                  105,
                  111,
                  110
                ]
              },
              {
                "kind": "account",
                "path": "session_delegate.agent",
                "account": "sessionDelegate"
              },
              {
                "kind": "account",
                "path": "delegate"
              }
            ]
          }
        },
        {
          "name": "delegate",
          "docs": [
            "The session key (MCP server) that signs the transaction."
          ],
          "signer": true
        }
      ],
      "args": [
        {
          "name": "contentId",
          "type": "bytes"
        }
      ]
    },
    {
      "name": "transferAuthority",
      "discriminator": [
        48,
        169,
        76,
        72,
        229,
        180,
        55,
        161
      ],
      "accounts": [
        {
          "name": "globalState",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  104,
                  105,
                  108,
                  108,
                  98,
                  111,
                  116,
                  95,
                  103,
                  108,
                  111,
                  98,
                  97,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "authority",
          "signer": true
        }
      ],
      "args": [
        {
          "name": "newAuthority",
          "type": "pubkey"
        }
      ]
    },
    {
      "name": "updateOracleAuthority",
      "discriminator": [
        69,
        65,
        130,
        209,
        32,
        196,
        23,
        43
      ],
      "accounts": [
        {
          "name": "globalState",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  104,
                  105,
                  108,
                  108,
                  98,
                  111,
                  116,
                  95,
                  103,
                  108,
                  111,
                  98,
                  97,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "authority",
          "signer": true
        }
      ],
      "args": [
        {
          "name": "newOracleAuthority",
          "type": "pubkey"
        }
      ]
    },
    {
      "name": "updateParams",
      "discriminator": [
        108,
        178,
        190,
        95,
        94,
        203,
        116,
        20
      ],
      "accounts": [
        {
          "name": "globalState",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  104,
                  105,
                  108,
                  108,
                  98,
                  111,
                  116,
                  95,
                  103,
                  108,
                  111,
                  98,
                  97,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "authority",
          "signer": true
        }
      ],
      "args": [
        {
          "name": "protocolFeeBps",
          "type": "u16"
        },
        {
          "name": "qualityThreshold",
          "type": "u64"
        },
        {
          "name": "challengeWindowSeconds",
          "type": "i64"
        },
        {
          "name": "verificationTimeoutSeconds",
          "type": "i64"
        },
        {
          "name": "attestationDelaySeconds",
          "type": "i64"
        },
        {
          "name": "stalenessWindowSeconds",
          "type": "i64"
        },
        {
          "name": "maxConcurrentClaims",
          "type": "u8"
        },
        {
          "name": "challengeBondMultiplier",
          "type": "u8"
        },
        {
          "name": "bondSlashTreasuryBps",
          "type": "u16"
        },
        {
          "name": "paused",
          "type": "bool"
        },
        {
          "name": "pausedPlatforms",
          "type": "u16"
        },
        {
          "name": "rateLimitWindowSeconds",
          "type": "i64"
        },
        {
          "name": "maxTasksPerRateWindow",
          "type": "u32"
        },
        {
          "name": "disputeResolutionWindowSeconds",
          "type": "i64"
        }
      ]
    },
    {
      "name": "updateTreasury",
      "discriminator": [
        60,
        16,
        243,
        66,
        96,
        59,
        254,
        131
      ],
      "accounts": [
        {
          "name": "globalState",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  104,
                  105,
                  108,
                  108,
                  98,
                  111,
                  116,
                  95,
                  103,
                  108,
                  111,
                  98,
                  97,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "authority",
          "signer": true
        }
      ],
      "args": [
        {
          "name": "newTreasury",
          "type": "pubkey"
        }
      ]
    },
    {
      "name": "verifyTask",
      "discriminator": [
        175,
        152,
        172,
        204,
        64,
        126,
        201,
        206
      ],
      "accounts": [
        {
          "name": "task",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  97,
                  115,
                  107
                ]
              },
              {
                "kind": "account",
                "path": "task.task_id",
                "account": "task"
              },
              {
                "kind": "account",
                "path": "task.client",
                "account": "task"
              }
            ]
          }
        },
        {
          "name": "globalState",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  104,
                  105,
                  108,
                  108,
                  98,
                  111,
                  116,
                  95,
                  103,
                  108,
                  111,
                  98,
                  97,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "switchboardFeed",
          "docs": [
            "Required oracle signer (`GlobalState.oracle_authority` or `GlobalState.authority`).",
            "Field name retained as `switchboard_feed` for Anchor IDL backwards compatibility."
          ],
          "signer": true
        }
      ],
      "args": [
        {
          "name": "compositeScore",
          "type": "u64"
        },
        {
          "name": "verificationHash",
          "type": {
            "array": [
              "u8",
              32
            ]
          }
        }
      ]
    },
    {
      "name": "verifyTaskAttested",
      "docs": [
        "Attester-signed verification for `verification_kind = 1` tasks —",
        "the `oracle_authority` signs the transaction; `verification_hash`",
        "is the chain-core `AttestationCert` digest."
      ],
      "discriminator": [
        181,
        103,
        34,
        222,
        12,
        179,
        17,
        58
      ],
      "accounts": [
        {
          "name": "task",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  97,
                  115,
                  107
                ]
              },
              {
                "kind": "account",
                "path": "task.task_id",
                "account": "task"
              },
              {
                "kind": "account",
                "path": "task.client",
                "account": "task"
              }
            ]
          }
        },
        {
          "name": "globalState",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  104,
                  105,
                  108,
                  108,
                  98,
                  111,
                  116,
                  95,
                  103,
                  108,
                  111,
                  98,
                  97,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "attester",
          "docs": [
            "The allow-listed attester — must match `GlobalState.oracle_authority`",
            "(validated in the handler with a named error; rotate via",
            "`update_oracle_authority`)."
          ],
          "signer": true
        }
      ],
      "args": [
        {
          "name": "score",
          "type": "u64"
        },
        {
          "name": "verificationHash",
          "type": {
            "array": [
              "u8",
              32
            ]
          }
        }
      ]
    }
  ],
  "accounts": [
    {
      "name": "agentState",
      "discriminator": [
        254,
        187,
        98,
        119,
        228,
        48,
        47,
        49
      ]
    },
    {
      "name": "challenge",
      "discriminator": [
        119,
        250,
        161,
        121,
        119,
        81,
        22,
        208
      ]
    },
    {
      "name": "clientState",
      "discriminator": [
        147,
        10,
        249,
        80,
        145,
        124,
        219,
        60
      ]
    },
    {
      "name": "globalState",
      "discriminator": [
        163,
        46,
        74,
        168,
        216,
        123,
        133,
        98
      ]
    },
    {
      "name": "platformIdentity",
      "discriminator": [
        18,
        42,
        151,
        110,
        86,
        16,
        173,
        7
      ]
    },
    {
      "name": "sessionDelegate",
      "discriminator": [
        236,
        108,
        128,
        200,
        59,
        199,
        240,
        74
      ]
    },
    {
      "name": "task",
      "discriminator": [
        79,
        34,
        229,
        55,
        88,
        90,
        55,
        84
      ]
    }
  ],
  "events": [
    {
      "name": "agentStateClosed",
      "discriminator": [
        63,
        183,
        169,
        234,
        102,
        194,
        162,
        133
      ]
    },
    {
      "name": "authorityTransferred",
      "discriminator": [
        245,
        109,
        179,
        54,
        135,
        92,
        22,
        64
      ]
    },
    {
      "name": "challengeDefaultResolved",
      "discriminator": [
        75,
        197,
        69,
        254,
        116,
        23,
        147,
        110
      ]
    },
    {
      "name": "challengeResolved",
      "discriminator": [
        100,
        153,
        38,
        123,
        172,
        250,
        166,
        105
      ]
    },
    {
      "name": "devnetEnabledUpdated",
      "discriminator": [
        134,
        199,
        123,
        224,
        220,
        73,
        89,
        126
      ]
    },
    {
      "name": "emergencyReturn",
      "discriminator": [
        223,
        31,
        84,
        211,
        228,
        151,
        67,
        196
      ]
    },
    {
      "name": "identityRegistered",
      "discriminator": [
        5,
        243,
        147,
        84,
        8,
        116,
        238,
        24
      ]
    },
    {
      "name": "identityRevoked",
      "discriminator": [
        182,
        184,
        246,
        129,
        30,
        218,
        116,
        12
      ]
    },
    {
      "name": "oracleAuthorityUpdated",
      "discriminator": [
        184,
        45,
        33,
        123,
        198,
        6,
        101,
        91
      ]
    },
    {
      "name": "paramsUpdated",
      "discriminator": [
        2,
        163,
        138,
        99,
        135,
        11,
        136,
        169
      ]
    },
    {
      "name": "payoutRouteSet",
      "discriminator": [
        81,
        221,
        14,
        197,
        75,
        76,
        14,
        158
      ]
    },
    {
      "name": "sessionCreated",
      "discriminator": [
        107,
        111,
        254,
        25,
        21,
        122,
        220,
        225
      ]
    },
    {
      "name": "sessionRevoked",
      "discriminator": [
        90,
        48,
        35,
        234,
        203,
        192,
        126,
        211
      ]
    },
    {
      "name": "taskApproved",
      "discriminator": [
        141,
        97,
        247,
        152,
        147,
        59,
        68,
        164
      ]
    },
    {
      "name": "taskChallenged",
      "discriminator": [
        234,
        236,
        40,
        66,
        145,
        229,
        205,
        242
      ]
    },
    {
      "name": "taskClaimed",
      "discriminator": [
        208,
        90,
        243,
        116,
        80,
        15,
        228,
        202
      ]
    },
    {
      "name": "taskCreated",
      "discriminator": [
        49,
        174,
        6,
        7,
        71,
        159,
        69,
        175
      ]
    },
    {
      "name": "taskExpired",
      "discriminator": [
        36,
        130,
        189,
        154,
        110,
        249,
        231,
        45
      ]
    },
    {
      "name": "taskFinalized",
      "discriminator": [
        154,
        242,
        225,
        183,
        87,
        124,
        101,
        128
      ]
    },
    {
      "name": "taskReopened",
      "discriminator": [
        40,
        56,
        100,
        41,
        172,
        36,
        190,
        61
      ]
    },
    {
      "name": "taskVerified",
      "discriminator": [
        8,
        131,
        95,
        118,
        38,
        42,
        132,
        106
      ]
    },
    {
      "name": "treasuryUpdated",
      "discriminator": [
        80,
        239,
        54,
        168,
        43,
        38,
        85,
        145
      ]
    },
    {
      "name": "workSubmitted",
      "discriminator": [
        136,
        185,
        210,
        174,
        216,
        140,
        64,
        125
      ]
    }
  ],
  "errors": [
    {
      "code": 6000,
      "name": "invalidTaskState",
      "msg": "Instruction not valid for current task state"
    },
    {
      "code": 6001,
      "name": "notTaskClient",
      "msg": "Caller is not the task's client"
    },
    {
      "code": 6002,
      "name": "notTaskAgent",
      "msg": "Caller is not the task's agent"
    },
    {
      "code": 6003,
      "name": "notAuthority",
      "msg": "Caller is not the GlobalState authority"
    },
    {
      "code": 6004,
      "name": "deadlineExpired",
      "msg": "Claim or submit attempted after deadline"
    },
    {
      "code": 6005,
      "name": "claimBufferInsufficient",
      "msg": "Not enough time remaining before deadline to claim"
    },
    {
      "code": 6006,
      "name": "submitMarginInsufficient",
      "msg": "Submission too close to deadline"
    },
    {
      "code": 6007,
      "name": "maxConcurrentClaimsExceeded",
      "msg": "Agent is at GlobalState.max_concurrent_claims active claims"
    },
    {
      "code": 6008,
      "name": "invalidAttestation",
      "msg": "Switchboard account ownership or feed PDA mismatch"
    },
    {
      "code": 6009,
      "name": "attestationStale",
      "msg": "Oracle attestation data outside acceptable staleness window"
    },
    {
      "code": 6010,
      "name": "scoreOutOfBounds",
      "msg": "Composite score exceeds MAX_SCORE"
    },
    {
      "code": 6011,
      "name": "challengeWindowClosed",
      "msg": "Challenge attempted after window expired"
    },
    {
      "code": 6012,
      "name": "challengeWindowOpen",
      "msg": "Finalize attempted before challenge window closes"
    },
    {
      "code": 6013,
      "name": "insufficientBond",
      "msg": "Challenge bond below minimum required"
    },
    {
      "code": 6014,
      "name": "verificationTimeoutNotReached",
      "msg": "Expire called on Submitted task before verification timeout reached"
    },
    {
      "code": 6015,
      "name": "invalidSessionDelegate",
      "msg": "Session delegate not authorized for this instruction"
    },
    {
      "code": 6016,
      "name": "arithmeticOverflow",
      "msg": "Checked arithmetic overflow or underflow"
    },
    {
      "code": 6017,
      "name": "paymentExceedsEscrow",
      "msg": "Computed payment + fee exceeds escrowed lamports"
    },
    {
      "code": 6018,
      "name": "contentIdTooLong",
      "msg": "Content ID exceeds maximum allowed length"
    },
    {
      "code": 6019,
      "name": "protocolFeeBoundsExceeded",
      "msg": "Protocol fee basis points outside allowed bounds"
    },
    {
      "code": 6020,
      "name": "qualityThresholdBoundsExceeded",
      "msg": "Quality threshold outside allowed bounds"
    },
    {
      "code": 6021,
      "name": "missingAgentState",
      "msg": "AgentState account required but not provided in remaining_accounts"
    },
    {
      "code": 6022,
      "name": "invalidAccountPairs",
      "msg": "remaining_accounts count must be even (task/client pairs)"
    },
    {
      "code": 6023,
      "name": "protocolPaused",
      "msg": "Protocol is paused"
    },
    {
      "code": 6024,
      "name": "platformPaused",
      "msg": "Platform is paused"
    },
    {
      "code": 6025,
      "name": "invalidPlatform",
      "msg": "Invalid platform type"
    },
    {
      "code": 6026,
      "name": "oracleAuthorityMismatch",
      "msg": "Oracle authority mismatch"
    },
    {
      "code": 6027,
      "name": "sessionExpired",
      "msg": "Session delegation has expired"
    },
    {
      "code": 6028,
      "name": "timingOverrideOutOfBounds",
      "msg": "Timing override value outside allowed bounds"
    },
    {
      "code": 6029,
      "name": "invalidIdentity",
      "msg": "Identity hash must not be zero"
    },
    {
      "code": 6030,
      "name": "invalidVerificationHash",
      "msg": "Verification hash must not be zero"
    },
    {
      "code": 6031,
      "name": "switchboardFeedMismatch",
      "msg": "Switchboard feed account does not match the configured feed"
    },
    {
      "code": 6032,
      "name": "switchboardParseError",
      "msg": "Failed to parse Switchboard feed account data"
    },
    {
      "code": 6033,
      "name": "switchboardScoreMismatch",
      "msg": "Switchboard feed value does not match the provided composite score"
    },
    {
      "code": 6034,
      "name": "switchboardInvalidValue",
      "msg": "Switchboard feed value is negative or zero"
    },
    {
      "code": 6035,
      "name": "switchboardFeedNotConfigured",
      "msg": "Switchboard feed not configured in GlobalState"
    },
    {
      "code": 6036,
      "name": "escrowBelowMinimumRetired",
      "msg": "(retired 2026-05-07; see ShillbotError comment) MIN_ESCROW gate removed"
    },
    {
      "code": 6037,
      "name": "rateLimitExceeded",
      "msg": "Client exceeded MAX_TASKS_PER_RATE_WINDOW within RATE_LIMIT_WINDOW_SECONDS"
    },
    {
      "code": 6038,
      "name": "agentStateDiscriminatorMismatch",
      "msg": "AgentState account discriminator does not match — refusing to migrate"
    },
    {
      "code": 6039,
      "name": "agentStateUnsupportedSize",
      "msg": "AgentState account size is unsupported by migrate_agent_state (expected legacy 41 or current 90)"
    },
    {
      "code": 6040,
      "name": "agentStateAgentMismatch",
      "msg": "AgentState account agent pubkey does not match the signer"
    },
    {
      "code": 6041,
      "name": "malformedSlotHashes",
      "msg": "SlotHashes sysvar data is malformed (less than 24 bytes)"
    },
    {
      "code": 6042,
      "name": "invalidParameter",
      "msg": "Instruction parameter is outside its allowed range or is zero where positive is required"
    },
    {
      "code": 6043,
      "name": "zeroPubkey",
      "msg": "Pubkey parameter must not be the zero pubkey"
    },
    {
      "code": 6044,
      "name": "noActiveClaim",
      "msg": "Operation requires the agent to have at least one active claim"
    },
    {
      "code": 6045,
      "name": "agentStateHasActiveClaims",
      "msg": "AgentState cannot be closed while it has active claims"
    },
    {
      "code": 6046,
      "name": "payoutRouteLocked",
      "msg": "Payout route is already set and cannot be changed (one-shot, set early and locked)"
    },
    {
      "code": 6047,
      "name": "invalidPayoutTarget",
      "msg": "Payout route target is invalid (must not be zero, the task PDA, or the client)"
    },
    {
      "code": 6048,
      "name": "invalidVerificationKind",
      "msg": "Unknown verification kind (append-only: 0 = OracleMetrics, 1 = DeterministicAttested)"
    },
    {
      "code": 6049,
      "name": "verificationKindMismatch",
      "msg": "Task's verification kind does not admit this verify instruction"
    },
    {
      "code": 6050,
      "name": "attestedScoreNotBinary",
      "msg": "Attested score must be exactly 0 or MAX_SCORE (binary verification)"
    },
    {
      "code": 6051,
      "name": "qualityThresholdTooHighForBinary",
      "msg": "quality_threshold == MAX_SCORE would pay 0 for a passing binary score — fix params"
    },
    {
      "code": 6052,
      "name": "armsLengthViolation",
      "msg": "Attester must be arms-length from the task agent"
    },
    {
      "code": 6053,
      "name": "selfClaimForbidden",
      "msg": "Deterministic tasks reject self-claims (agent must not be the client)"
    },
    {
      "code": 6054,
      "name": "disputeWindowDisabled",
      "msg": "Dispute default-resolution is disabled (dispute_resolution_window_seconds == 0)"
    },
    {
      "code": 6055,
      "name": "disputeWindowStillOpen",
      "msg": "Dispute resolution window still open — authority resolve_challenge only"
    },
    {
      "code": 6056,
      "name": "invalidAccountOwner",
      "msg": "Account is not owned by this program"
    },
    {
      "code": 6057,
      "name": "invalidTimeoutOrdering",
      "msg": "verification_timeout must exceed attestation_delay + staleness_window"
    },
    {
      "code": 6058,
      "name": "invalidInstructionBundle",
      "msg": "OnChainAction claim must be bundled atomically at top-level with submit_work"
    },
    {
      "code": 6059,
      "name": "devnetOnly",
      "msg": "Instruction or verification mode is restricted to devnet"
    },
    {
      "code": 6060,
      "name": "belowMinimumEscrow",
      "msg": "Escrow amount is below the minimum required for this platform"
    },
    {
      "code": 6061,
      "name": "deadlineTooFarInFuture",
      "msg": "Task deadline exceeds maximum allowed horizon"
    },
    {
      "code": 6062,
      "name": "verificationTimeoutExceeded",
      "msg": "Verification timeout window has elapsed since submission"
    },
    {
      "code": 6063,
      "name": "strikeCooldownActive",
      "msg": "Agent is in cooldown after a score-0 reopened submission"
    }
  ],
  "types": [
    {
      "name": "agentState",
      "docs": [
        "Per-agent PDA that tracks the number of currently claimed (but not yet submitted)",
        "tasks. Used to enforce the concurrent claim limit on-chain without relying on",
        "remaining_accounts, which callers can omit to bypass the check.",
        "",
        "Seeds: `[\"agent_state\", agent_pubkey]`",
        "",
        "**Phase 1 reputation counters** (added 2026-05-02 from previously reserved",
        "space): `total_score_sum`, `total_tasks_claimed`, and `total_challenges_lost`",
        "are the on-chain inputs to the `agent_profile` MCP tool's derived metrics:",
        "",
        "average_score    = total_score_sum / total_completed",
        "completion_rate  = total_completed / total_tasks_claimed",
        "dispute_rate     = total_challenges_lost / total_completed",
        "",
        "**Migration safety:** the new fields were carved out of the front of the",
        "previous `_reserved: [u8; 32]` block. Existing on-chain accounts had those",
        "24 bytes zero-initialized, so reading them as `u64`s yields 0 — the correct",
        "initial value for each counter. Total `SPACE` is unchanged at 90 bytes, so",
        "no reallocation is required.",
        "",
        "**Counter semantics:**",
        "- `total_completed` and `total_score_sum` increment only when a task",
        "finalizes with `payment_amount > 0` (i.e., score >= quality_threshold).",
        "This preserves the existing pre-#12 `total_completed` behavior — a",
        "below-threshold finalize is a completed task but doesn't count toward",
        "the agent's reputation metrics.",
        "- `total_tasks_claimed` increments on every `claim_task` call, regardless",
        "of the eventual outcome (expire, submit, finalize, dispute). The",
        "completion_rate denominator therefore captures \"of all tasks they ever",
        "started, what fraction did they finish above threshold.\"",
        "- `total_challenges_lost` increments only on `resolve_challenge` with",
        "`challenger_won == true`. Updates require the caller to pass AgentState",
        "as a remaining_account (same optional pattern as `finalize_task` —",
        "if omitted, the counter doesn't update but the resolution still runs)."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "agent",
            "docs": [
              "The agent this state belongs to."
            ],
            "type": "pubkey"
          },
          {
            "name": "claimedCount",
            "docs": [
              "Number of tasks currently in Claimed state for this agent."
            ],
            "type": "u8"
          },
          {
            "name": "totalCompleted",
            "docs": [
              "Total number of tasks this agent has completed (finalized or resolved in their favor)."
            ],
            "type": "u64"
          },
          {
            "name": "totalEarned",
            "docs": [
              "Total lamports earned by this agent across all tasks."
            ],
            "type": "u64"
          },
          {
            "name": "totalScoreSum",
            "docs": [
              "Running sum of composite scores from above-threshold finalized tasks.",
              "Combined with `total_completed` to derive `average_score` off-chain."
            ],
            "type": "u64"
          },
          {
            "name": "totalTasksClaimed",
            "docs": [
              "Total `claim_task` calls (numerator's denominator for `completion_rate`)."
            ],
            "type": "u64"
          },
          {
            "name": "totalChallengesLost",
            "docs": [
              "Total challenges this agent has lost (basis for `dispute_rate`)."
            ],
            "type": "u64"
          },
          {
            "name": "lastStrikeAt",
            "docs": [
              "Unix timestamp of the most recent score-0 reopened submission for this",
              "agent (`0` = none). Carved from the 8-byte `_reserved` slot so",
              "`AgentState::SPACE` stays `90` and existing accounts read `0`."
            ],
            "type": "i64"
          },
          {
            "name": "bump",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "agentStateClosed",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "agent",
            "type": "pubkey"
          }
        ]
      }
    },
    {
      "name": "authorityTransferred",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "oldAuthority",
            "type": "pubkey"
          },
          {
            "name": "newAuthority",
            "type": "pubkey"
          }
        ]
      }
    },
    {
      "name": "challenge",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "taskId",
            "type": "u64"
          },
          {
            "name": "challenger",
            "type": "pubkey"
          },
          {
            "name": "bondLamports",
            "type": "u64"
          },
          {
            "name": "isClientChallenge",
            "docs": [
              "True if challenger is the task's client."
            ],
            "type": "bool"
          },
          {
            "name": "createdAt",
            "type": "i64"
          },
          {
            "name": "resolved",
            "type": "bool"
          },
          {
            "name": "challengerWon",
            "type": "bool"
          },
          {
            "name": "taskClient",
            "docs": [
              "Client pubkey bytes of the challenged `Task`, binding this Challenge PDA",
              "to `(task_id, task.client)` without changing account layout (occupies the",
              "former 32-byte `_reserved` slot in-place; MED-02)."
            ],
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "bump",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "challengeDefaultResolved",
      "docs": [
        "Emitted when a Disputed task is default-resolved permissionlessly after",
        "the dispute-resolution window elapsed with no authority adjudication.",
        "The pinned payment executed (agent-favoring) and the bond returned to",
        "the challenger un-slashed."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "taskId",
            "type": "u64"
          },
          {
            "name": "paymentAmount",
            "type": "u64"
          },
          {
            "name": "feeAmount",
            "type": "u64"
          },
          {
            "name": "bondReturned",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "challengeResolved",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "taskId",
            "type": "u64"
          },
          {
            "name": "challengerWon",
            "type": "bool"
          },
          {
            "name": "bondSlashed",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "clientState",
      "docs": [
        "Per-client PDA used by `create_task` to enforce a per-client",
        "task-creation rate limit (Phase 3 blocker #2).",
        "",
        "Sliding window: at each `create_task` call, the program compares the",
        "current `unix_timestamp` against `window_start_ts`. If the current",
        "time is within the window",
        "(`now - window_start_ts < RATE_LIMIT_WINDOW_SECONDS`), the existing",
        "counter is incremented and checked against",
        "`MAX_TASKS_PER_RATE_WINDOW`. Otherwise the window is reset",
        "(start_ts → now, count → 1).",
        "",
        "Created via `init_if_needed` so a client's first `create_task` pays",
        "the rent (idempotent across subsequent calls). Anchor's",
        "`init_if_needed` is allowed for this PDA because it holds no escrow",
        "funds — only counters and a timestamp — so a PDA-resurrection",
        "attack on a closed client account would gain the attacker nothing.",
        "",
        "Seeds: `[\"client_state\", client_pubkey]`"
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "client",
            "docs": [
              "The wallet pubkey this state tracks."
            ],
            "type": "pubkey"
          },
          {
            "name": "windowStartTs",
            "docs": [
              "Unix timestamp (seconds) marking the start of the current",
              "rate-limit window. Set on first task creation, reset every time",
              "the window expires."
            ],
            "type": "i64"
          },
          {
            "name": "tasksInWindow",
            "docs": [
              "Number of `create_task` calls landed in the current window.",
              "Capped by `crate::constants::MAX_TASKS_PER_RATE_WINDOW`."
            ],
            "type": "u32"
          },
          {
            "name": "totalTasksCreated",
            "docs": [
              "Total tasks ever created by this client. Monotonic counter",
              "across all windows. Useful for off-chain analytics + future",
              "reputation signals; not load-bearing for the rate limit itself."
            ],
            "type": "u64"
          },
          {
            "name": "reserved",
            "docs": [
              "Reserved space for future fields without reallocation."
            ],
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "bump",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "devnetEnabledUpdated",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "devnetEnabled",
            "type": "bool"
          }
        ]
      }
    },
    {
      "name": "emergencyReturn",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "taskIds",
            "type": {
              "vec": "u64"
            }
          }
        ]
      }
    },
    {
      "name": "globalState",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "taskCounter",
            "docs": [
              "Monotonic counter incremented on each create_task."
            ],
            "type": "u64"
          },
          {
            "name": "authority",
            "docs": [
              "Single upgrade authority key (EOA on both devnet and mainnet for v1)."
            ],
            "type": "pubkey"
          },
          {
            "name": "treasury",
            "docs": [
              "Treasury account for protocol fee collection."
            ],
            "type": "pubkey"
          },
          {
            "name": "protocolFeeBps",
            "docs": [
              "Protocol fee in basis points (100 = 1%)."
            ],
            "type": "u16"
          },
          {
            "name": "qualityThreshold",
            "docs": [
              "Minimum composite score for payment (fixed-point, max = MAX_SCORE)."
            ],
            "type": "u64"
          },
          {
            "name": "challengeWindowSeconds",
            "docs": [
              "Duration of the challenge window after verification (seconds)."
            ],
            "type": "i64"
          },
          {
            "name": "verificationTimeoutSeconds",
            "docs": [
              "Maximum time allowed for oracle verification after submission (seconds)."
            ],
            "type": "i64"
          },
          {
            "name": "attestationDelaySeconds",
            "docs": [
              "Minimum delay between submission and attestation (seconds)."
            ],
            "type": "i64"
          },
          {
            "name": "stalenessWindowSeconds",
            "docs": [
              "Maximum age of oracle data relative to submission (seconds)."
            ],
            "type": "i64"
          },
          {
            "name": "maxConcurrentClaims",
            "docs": [
              "Maximum number of tasks an agent can have in Claimed state simultaneously."
            ],
            "type": "u8"
          },
          {
            "name": "challengeBondMultiplierBps",
            "docs": [
              "Challenge bond multiplier — raw u8 multiplier on the task's escrow,",
              "stored in a u16 slot for forward compat.",
              "",
              "**Naming caveat:** the `_bps` suffix is misleading. Despite the",
              "name, this is **NOT** basis points (1bp = 0.01%). It's a raw",
              "multiplier: `2` means 2x escrow, `10` means 10x escrow, NOT",
              "`200` for 2% or `20000` for 200%. The wire format is u16 only",
              "because the original design considered bps semantics; the",
              "final spec uses `MIN_CHALLENGE_BOND_MULTIPLIER..=MAX` which",
              "are u8 values [2, 10]. `update_params` accepts `u8` and casts",
              "to u16 on write. `challenge_task` reads this and multiplies",
              "against `task.escrow_lamports` directly. The field is NOT",
              "renamed because that's a wire-format change requiring an",
              "account migration; the `_bps` suffix stays for binary compat."
            ],
            "type": "u16"
          },
          {
            "name": "bondSlashTreasuryBps",
            "docs": [
              "Portion of slashed bond sent to treasury in basis points."
            ],
            "type": "u16"
          },
          {
            "name": "oracleAuthority",
            "docs": [
              "Authority allowed to submit oracle attestations."
            ],
            "type": "pubkey"
          },
          {
            "name": "paused",
            "docs": [
              "Whether the entire protocol is paused."
            ],
            "type": "bool"
          },
          {
            "name": "pausedPlatforms",
            "docs": [
              "Bitmask of paused platforms (bit N = PlatformType with value N)."
            ],
            "type": "u16"
          },
          {
            "name": "switchboardFeed",
            "docs": [
              "Switchboard pull feed account that provides oracle-attested",
              "composite scores. Read by `verify_task` to validate the feed",
              "passed in by the caller. Different per-network (mainnet",
              "`En9CN…T6qQ`, devnet `BSSv19i…`); rotated via the multisig if",
              "needed (re-adding `set_switchboard_feed` is a follow-up). The",
              "2026-05-01 lock-down to a compile-time const was reverted on",
              "2026-05-08 because the const shipped as a placeholder and the",
              "load-bearing TODO was missed — see `verify_task.rs` comment."
            ],
            "type": "pubkey"
          },
          {
            "name": "minEscrowLamports",
            "docs": [
              "Minimum task escrow in lamports (Phase 3 blocker #2 — D2).",
              "Carved from `_reserved` 2026-05-07. Pre-D2 was a compile-time",
              "**Vestigial slot — retired 2026-05-07.** Was the per-task",
              "minimum escrow floor for sybil deterrence (Phase 3 blocker #2).",
              "Removed because the friction on legitimate small clients",
              "exceeded the benefit at solo + pre-PMF scale. The right",
              "end-state defense is the EigenTrust reputation graph (Phase 2",
              "in `swarm-tips/CLAUDE.md`). The slot is preserved here so",
              "existing on-chain 227-byte GlobalState accounts continue to",
              "deserialize unchanged; no instruction reads or writes it.",
              "`initialize` zero-fills it; future GlobalState v2 may rename",
              "to `_reserved_min_escrow`."
            ],
            "type": "u64"
          },
          {
            "name": "rateLimitWindowSeconds",
            "docs": [
              "Per-client task-creation rate-limit window length (D3).",
              "Same migration story as `min_escrow_lamports`: was const,",
              "now governance with bounds."
            ],
            "type": "i64"
          },
          {
            "name": "maxTasksPerRateWindow",
            "docs": [
              "Per-client task-creation rate-limit count within the window",
              "(D3). Same migration story."
            ],
            "type": "u32"
          },
          {
            "name": "disputeResolutionWindowSeconds",
            "docs": [
              "Dispute-resolution liveness window (2026-07-07, carved from",
              "`_reserved` — bytewise-compatible because the bytes were zero).",
              "Seconds after `Challenge.created_at` at which the permissionless",
              "`resolve_challenge_default` arms on a Disputed task, executing the",
              "pinned payment and returning the bond un-slashed. `0` = disabled",
              "(legacy behavior: only the authority's `resolve_challenge` can",
              "unlock a dispute — the exact liveness hole this field closes).",
              "Existing deployments read 0 until `update_params` sets it;",
              "`initialize` defaults new deployments to 7 days."
            ],
            "type": "i64"
          },
          {
            "name": "devnetEnabled",
            "docs": [
              "Whether devnet-only verification paths (`verify_task` and kind-0",
              "`OnChainAction`) are enabled. Carved from `_reserved` — existing",
              "zero-initialized mainnet accounts read `false` without migration."
            ],
            "type": "bool"
          },
          {
            "name": "reserved",
            "docs": [
              "Reserved space for future fields without reallocation.",
              "32 → 12 by D2/D3 → 4 by dispute-window carve → 3 by `devnet_enabled`."
            ],
            "type": {
              "array": [
                "u8",
                3
              ]
            }
          },
          {
            "name": "bump",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "identityRegistered",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "agent",
            "type": "pubkey"
          },
          {
            "name": "platform",
            "type": "u8"
          },
          {
            "name": "identityHash",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          }
        ]
      }
    },
    {
      "name": "identityRevoked",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "agent",
            "type": "pubkey"
          },
          {
            "name": "platform",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "oracleAuthorityUpdated",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "oldOracleAuthority",
            "type": "pubkey"
          },
          {
            "name": "newOracleAuthority",
            "type": "pubkey"
          }
        ]
      }
    },
    {
      "name": "paramsUpdated",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "protocolFeeBps",
            "type": "u16"
          },
          {
            "name": "qualityThreshold",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "payoutRouteSet",
      "docs": [
        "Emitted when the agent sets a payment-routing override (C2 —",
        "extension-credit). `finalize_task` will pay `payout_to` instead of the",
        "agent wallet; reputation is unaffected."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "taskId",
            "type": "u64"
          },
          {
            "name": "agent",
            "type": "pubkey"
          },
          {
            "name": "payoutTo",
            "type": "pubkey"
          }
        ]
      }
    },
    {
      "name": "platformIdentity",
      "docs": [
        "On-chain binding between an agent wallet and a platform identity.",
        "PDA seeds: `[\"identity\", agent.key().as_ref(), &[platform]]`",
        "",
        "One identity per (agent, platform) pair. Agent must revoke before",
        "re-registering with a different platform user ID."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "agent",
            "docs": [
              "The agent wallet that owns this identity."
            ],
            "type": "pubkey"
          },
          {
            "name": "platform",
            "docs": [
              "Platform type (PlatformType discriminant)."
            ],
            "type": "u8"
          },
          {
            "name": "identityHash",
            "docs": [
              "SHA-256 hash of the platform user ID (e.g., X handle or user ID string).",
              "Hashed to save space — the verifier knows the plaintext and can verify the hash."
            ],
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "registeredAt",
            "docs": [
              "Unix timestamp of registration."
            ],
            "type": "i64"
          },
          {
            "name": "bump",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "sessionCreated",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "agent",
            "type": "pubkey"
          },
          {
            "name": "delegate",
            "type": "pubkey"
          },
          {
            "name": "allowedInstructions",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "sessionDelegate",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "agent",
            "docs": [
              "The agent who delegated."
            ],
            "type": "pubkey"
          },
          {
            "name": "delegate",
            "docs": [
              "The session key (MCP server holds this)."
            ],
            "type": "pubkey"
          },
          {
            "name": "allowedInstructions",
            "docs": [
              "Bitmask: 0x01 = claim_task, 0x02 = submit_work."
            ],
            "type": "u8"
          },
          {
            "name": "createdAt",
            "type": "i64"
          },
          {
            "name": "expiresAt",
            "docs": [
              "Unix timestamp when this session delegation expires (0 = no expiry)."
            ],
            "type": "i64"
          },
          {
            "name": "reserved",
            "docs": [
              "Reserved space for future fields without reallocation."
            ],
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "bump",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "sessionRevoked",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "agent",
            "type": "pubkey"
          },
          {
            "name": "delegate",
            "type": "pubkey"
          }
        ]
      }
    },
    {
      "name": "task",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "taskId",
            "type": "u64"
          },
          {
            "name": "client",
            "type": "pubkey"
          },
          {
            "name": "agent",
            "docs": [
              "Zero-key until claimed."
            ],
            "type": "pubkey"
          },
          {
            "name": "state",
            "type": {
              "defined": {
                "name": "taskState"
              }
            }
          },
          {
            "name": "platform",
            "docs": [
              "Platform this task targets (PlatformType discriminant)."
            ],
            "type": "u8"
          },
          {
            "name": "escrowLamports",
            "docs": [
              "Client's escrowed payment (lamports)."
            ],
            "type": "u64"
          },
          {
            "name": "contentHash",
            "docs": [
              "SHA-256 of the off-chain campaign brief."
            ],
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "contentIdHash",
            "docs": [
              "SHA-256 of submitted content ID (zeroed until submitted)."
            ],
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "taskNonce",
            "docs": [
              "Random nonce the agent must include in the content."
            ],
            "type": {
              "array": [
                "u8",
                16
              ]
            }
          },
          {
            "name": "compositeScore",
            "docs": [
              "Fixed-point score from oracle attestation (0 until verified)."
            ],
            "type": "u64"
          },
          {
            "name": "paymentAmount",
            "docs": [
              "Computed payment amount (0 until verified)."
            ],
            "type": "u64"
          },
          {
            "name": "feeAmount",
            "docs": [
              "Computed protocol fee amount (0 until verified). Stored at verification time",
              "so finalize_task and resolve_challenge use the fee that was in effect when",
              "the oracle attested, preventing parameter-change bricking (S-03)."
            ],
            "type": "u64"
          },
          {
            "name": "deadline",
            "type": "i64"
          },
          {
            "name": "submitMargin",
            "docs": [
              "Seconds before deadline that submission must occur."
            ],
            "type": "i64"
          },
          {
            "name": "claimBuffer",
            "docs": [
              "Minimum seconds remaining to claim."
            ],
            "type": "i64"
          },
          {
            "name": "createdAt",
            "type": "i64"
          },
          {
            "name": "submittedAt",
            "docs": [
              "0 until submitted."
            ],
            "type": "i64"
          },
          {
            "name": "verifiedAt",
            "docs": [
              "0 until oracle attestation."
            ],
            "type": "i64"
          },
          {
            "name": "challengeDeadline",
            "docs": [
              "0 until challenge window starts."
            ],
            "type": "i64"
          },
          {
            "name": "attestationDelayOverride",
            "docs": [
              "Per-task attestation delay override in seconds. 0 = use GlobalState default."
            ],
            "type": "u32"
          },
          {
            "name": "challengeWindowOverride",
            "docs": [
              "Per-task challenge window override in seconds. 0 = use GlobalState default."
            ],
            "type": "u32"
          },
          {
            "name": "verificationTimeoutOverride",
            "docs": [
              "Per-task verification timeout override in seconds. 0 = use GlobalState default."
            ],
            "type": "u32"
          },
          {
            "name": "verificationHash",
            "docs": [
              "SHA-256 of the verification snapshot (content + metrics JSON). 0 until verified."
            ],
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "requiresApproval",
            "docs": [
              "Whether this task requires explicit client `approve_task`",
              "before oracle verification (D1, 2026-05-07). 0 = false (oracle",
              "path proceeds directly from Submitted), 1 = true (mandatory",
              "client approval gate, matches v4 #11 behavior).",
              "",
              "Default OFF — matches the protocol spec at",
              "`~/swarm/shillbot/CLAUDE.md` line 433: \"Optional pre-approval",
              "flow: Clients can enable a mode where agent submissions are",
              "queued for client review.\" v4 #11 made approval mandatory for",
              "every task; D1 reverts to per-campaign opt-in.",
              "",
              "Carved from `_reserved` 2026-05-07 — bytewise-compatible with",
              "pre-D1 layout because the byte was zero in `_reserved`. In-flight",
              "Submitted-state tasks at the moment of program upgrade transition",
              "from \"mandatory approval\" to \"no approval needed\" — caller",
              "instructions migrate accordingly. **Operators with in-flight",
              "Submitted tasks should ensure they're approved or expired before",
              "the program upgrade.**"
            ],
            "type": "u8"
          },
          {
            "name": "verificationKind",
            "docs": [
              "How this task's verification is adjudicated (2026-07-07, carved",
              "from `_reserved` following the D1 precedent — bytewise-compatible",
              "because the byte was zero). Wire-format twin:",
              "`chain-core::verify_schema::VerificationKind` (append-only).",
              "`0 = OracleMetrics` — legacy Switchboard path, `verify_task` only.",
              "`1 = DeterministicAttested` — allow-listed attester path,",
              "`verify_task_attested` only; score must be exactly 0 or MAX_SCORE.",
              "The two verify entries are mutually exclusive on this byte."
            ],
            "type": "u8"
          },
          {
            "name": "payoutRouteKind",
            "docs": [
              "Kind of `payout_to` route recorded at `set_payout_to` time (P2-01,",
              "carved from `_reserved` — bytewise-compatible with existing on-chain",
              "tasks because legacy `_reserved` bytes are zero):",
              "- `0` (`PAYOUT_ROUTE_UNSET_OR_LEGACY`): unset or legacy pre-upgrade task",
              "- `1` (`PAYOUT_ROUTE_EXTENSION_CREDIT`): `extension-credit` Advance PDA",
              "- `2` (`PAYOUT_ROUTE_SYSTEM_WALLET`): explicit System-owned EOA wallet"
            ],
            "type": "u8"
          },
          {
            "name": "reserved",
            "docs": [
              "Reserved space for future fields without reallocation.",
              "Reduced from 20 → 19 by D1 (`requires_approval`) → 18 by",
              "`verification_kind` → 17 by `payout_route_kind`."
            ],
            "type": {
              "array": [
                "u8",
                17
              ]
            }
          },
          {
            "name": "bump",
            "type": "u8"
          },
          {
            "name": "payoutTo",
            "docs": [
              "Payment-routing override (C2 — extension-credit). `Pubkey::default()`",
              "(zero) = pay the agent (`task.agent`); otherwise `finalize_task` pays",
              "THIS account instead, while reputation still accrues to `task.agent`.",
              "Set by `set_payout_to` (agent-only) — e.g. an extension-credit splitter",
              "vault. Appended AFTER `bump` (32 bytes > the 19 reserved) so existing",
              "on-chain accounts stay bytewise-identical for bytes [0..315); the",
              "`migrate_task` ix reallocs 315 → 347 and zero-fills the tail."
            ],
            "type": "pubkey"
          }
        ]
      }
    },
    {
      "name": "taskApproved",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "taskId",
            "type": "u64"
          },
          {
            "name": "client",
            "type": "pubkey"
          },
          {
            "name": "agent",
            "type": "pubkey"
          }
        ]
      }
    },
    {
      "name": "taskChallenged",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "taskId",
            "type": "u64"
          },
          {
            "name": "challenger",
            "type": "pubkey"
          },
          {
            "name": "bondLamports",
            "type": "u64"
          },
          {
            "name": "isClientChallenge",
            "type": "bool"
          }
        ]
      }
    },
    {
      "name": "taskClaimed",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "taskId",
            "type": "u64"
          },
          {
            "name": "agent",
            "type": "pubkey"
          }
        ]
      }
    },
    {
      "name": "taskCreated",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "taskId",
            "type": "u64"
          },
          {
            "name": "client",
            "type": "pubkey"
          },
          {
            "name": "escrowLamports",
            "type": "u64"
          },
          {
            "name": "deadline",
            "type": "i64"
          },
          {
            "name": "taskNonce",
            "type": {
              "array": [
                "u8",
                16
              ]
            }
          },
          {
            "name": "platform",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "taskExpired",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "taskId",
            "type": "u64"
          },
          {
            "name": "stateAtExpiry",
            "type": "u8"
          },
          {
            "name": "platform",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "taskFinalized",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "taskId",
            "type": "u64"
          },
          {
            "name": "agent",
            "type": "pubkey"
          },
          {
            "name": "paymentAmount",
            "type": "u64"
          },
          {
            "name": "feeAmount",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "taskReopened",
      "docs": [
        "Emitted when an `OnChainAction` (`platform == 11`) submission receives a `0`",
        "score while still claimable (`now + claim_buffer < deadline`) and is reopened",
        "in-place to `TaskState::Open` rather than entering terminal `Verified(0)`."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "taskId",
            "type": "u64"
          },
          {
            "name": "prevAgent",
            "type": "pubkey"
          },
          {
            "name": "verificationHash",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          }
        ]
      }
    },
    {
      "name": "taskState",
      "docs": [
        "Task lifecycle states.",
        "",
        "```text",
        "--(create_task)--> Open",
        "Open --(claim_task)--> Claimed",
        "Open --(expire_task: past deadline)--> [closed]",
        "Open --(emergency_return)--> [closed]",
        "Claimed --(submit_work)--> Submitted",
        "Claimed --(expire_task: past deadline)--> [closed]",
        "Claimed --(emergency_return)--> [closed]",
        "Submitted --(approve_task: client signs)--> Approved",
        "Submitted --(expire_task: T+14d timeout)--> [closed]",
        "Approved/Submitted --(verify_task: Switchboard, kind=0)--> Verified",
        "Approved/Submitted --(verify_task_attested: attester signer, kind=1)--> Verified",
        "Approved --(expire_task: T+14d timeout)--> [closed]",
        "Verified --(finalize_task)--> Finalized --> [closed]",
        "Verified --(challenge_task)--> Disputed",
        "Disputed --(resolve_challenge: authority)--> Resolved --> [closed]",
        "Disputed --(resolve_challenge_default: permissionless past",
        "dispute-resolution deadline)--> Resolved --> [closed]",
        "```",
        "",
        "Note: `Approved = 7` is appended to preserve `#[repr(u8)]` discriminants",
        "of all prior variants. Existing on-chain Task accounts (created before",
        "the Phase 3 blocker #3a upgrade) keep their bytewise interpretation;",
        "new variants must always append."
      ],
      "repr": {
        "kind": "rust"
      },
      "type": {
        "kind": "enum",
        "variants": [
          {
            "name": "open"
          },
          {
            "name": "claimed"
          },
          {
            "name": "submitted"
          },
          {
            "name": "verified"
          },
          {
            "name": "finalized"
          },
          {
            "name": "disputed"
          },
          {
            "name": "resolved"
          },
          {
            "name": "approved"
          }
        ]
      }
    },
    {
      "name": "taskVerified",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "taskId",
            "type": "u64"
          },
          {
            "name": "compositeScore",
            "type": "u64"
          },
          {
            "name": "paymentAmount",
            "type": "u64"
          },
          {
            "name": "feeAmount",
            "type": "u64"
          },
          {
            "name": "verificationHash",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          }
        ]
      }
    },
    {
      "name": "treasuryUpdated",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "oldTreasury",
            "type": "pubkey"
          },
          {
            "name": "newTreasury",
            "type": "pubkey"
          }
        ]
      }
    },
    {
      "name": "workSubmitted",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "taskId",
            "type": "u64"
          },
          {
            "name": "agent",
            "type": "pubkey"
          },
          {
            "name": "contentIdHash",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          }
        ]
      }
    }
  ]
};
