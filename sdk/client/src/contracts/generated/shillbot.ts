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
      "name": "acceptAuthority",
      "discriminator": [
        107,
        86,
        198,
        91,
        33,
        12,
        107,
        160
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
          "name": "pendingAuthority",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  112,
                  101,
                  110,
                  100,
                  105,
                  110,
                  103,
                  95,
                  97,
                  117,
                  116,
                  104,
                  111,
                  114,
                  105,
                  116,
                  121
                ]
              }
            ]
          }
        },
        {
          "name": "newAuthority",
          "signer": true
        }
      ],
      "args": []
    },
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
      "name": "challengeTaskV2",
      "discriminator": [
        131,
        205,
        108,
        167,
        35,
        219,
        107,
        139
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
                  101,
                  95,
                  118,
                  50
                ]
              },
              {
                "kind": "account",
                "path": "task"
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
          "signer": true
        },
        {
          "name": "payer",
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
          "writable": true
        },
        {
          "name": "client",
          "writable": true
        },
        {
          "name": "treasury",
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
      "name": "proposeAuthority",
      "discriminator": [
        20,
        148,
        236,
        198,
        76,
        119,
        99,
        142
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
          "name": "pendingAuthority",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  112,
                  101,
                  110,
                  100,
                  105,
                  110,
                  103,
                  95,
                  97,
                  117,
                  116,
                  104,
                  111,
                  114,
                  105,
                  116,
                  121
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
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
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
          "writable": true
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
          "writable": true
        },
        {
          "name": "client",
          "writable": true
        },
        {
          "name": "challenger",
          "writable": true
        },
        {
          "name": "treasury",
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
          "writable": true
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
          "writable": true
        },
        {
          "name": "client",
          "writable": true
        },
        {
          "name": "challenger",
          "writable": true
        },
        {
          "name": "treasury",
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
      "name": "pendingAuthority",
      "discriminator": [
        108,
        91,
        208,
        174,
        216,
        189,
        207,
        93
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
      "name": "authorityProposed",
      "discriminator": [
        244,
        117,
        94,
        112,
        53,
        151,
        35,
        89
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
    },
    {
      "code": 6064,
      "name": "authorityTransferRequiresTwoStep",
      "msg": "Authority transfer requires 2-step propose_authority + accept_authority"
    }
  ],
  "types": [
    {
      "name": "agentState",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "agent",
            "type": "pubkey"
          },
          {
            "name": "claimedCount",
            "type": "u8"
          },
          {
            "name": "totalCompleted",
            "type": "u64"
          },
          {
            "name": "totalEarned",
            "type": "u64"
          },
          {
            "name": "totalScoreSum",
            "type": "u64"
          },
          {
            "name": "totalTasksClaimed",
            "type": "u64"
          },
          {
            "name": "totalChallengesLost",
            "type": "u64"
          },
          {
            "name": "lastStrikeAt",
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
      "name": "authorityProposed",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "currentAuthority",
            "type": "pubkey"
          },
          {
            "name": "pendingAuthority",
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
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "client",
            "type": "pubkey"
          },
          {
            "name": "windowStartTs",
            "type": "i64"
          },
          {
            "name": "tasksInWindow",
            "type": "u32"
          },
          {
            "name": "totalTasksCreated",
            "type": "u64"
          },
          {
            "name": "reserved",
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
            "type": "u64"
          },
          {
            "name": "authority",
            "type": "pubkey"
          },
          {
            "name": "treasury",
            "type": "pubkey"
          },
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
            "name": "challengeBondMultiplierBps",
            "type": "u16"
          },
          {
            "name": "bondSlashTreasuryBps",
            "type": "u16"
          },
          {
            "name": "oracleAuthority",
            "type": "pubkey"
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
            "name": "switchboardFeed",
            "type": "pubkey"
          },
          {
            "name": "minEscrowLamports",
            "type": "u64"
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
          },
          {
            "name": "devnetEnabled",
            "type": "bool"
          },
          {
            "name": "reserved",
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
      "name": "pendingAuthority",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "pendingAuthority",
            "type": "pubkey"
          },
          {
            "name": "bump",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "platformIdentity",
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
          },
          {
            "name": "registeredAt",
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
            "type": "pubkey"
          },
          {
            "name": "delegate",
            "type": "pubkey"
          },
          {
            "name": "allowedInstructions",
            "type": "u8"
          },
          {
            "name": "createdAt",
            "type": "i64"
          },
          {
            "name": "expiresAt",
            "type": "i64"
          },
          {
            "name": "reserved",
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
            "type": "u8"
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
            "name": "contentIdHash",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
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
            "name": "createdAt",
            "type": "i64"
          },
          {
            "name": "submittedAt",
            "type": "i64"
          },
          {
            "name": "verifiedAt",
            "type": "i64"
          },
          {
            "name": "challengeDeadline",
            "type": "i64"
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
            "name": "verificationHash",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "requiresApproval",
            "type": "u8"
          },
          {
            "name": "verificationKind",
            "type": "u8"
          },
          {
            "name": "payoutRouteKind",
            "type": "u8"
          },
          {
            "name": "reserved",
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
