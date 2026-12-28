/**
 * Program IDL in camelCase format in order to be used in JS/TS.
 *
 * Note that this is only a type helper and is not the actual IDL. The original
 * IDL can be found at `target/idl/coordination_game.json`.
 */
export type CoordinationGame = {
  "address": "2qqVk7kUqffnahiJpcQJCsSd8ErbEUgKTgCn1zYsw64P",
  "metadata": {
    "name": "coordinationGame",
    "version": "0.1.0",
    "spec": "0.1.0",
    "description": "Created with Anchor"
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
          "name": "globalConfig",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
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
      "name": "claimReward",
      "discriminator": [
        149,
        95,
        181,
        242,
        94,
        90,
        158,
        162
      ],
      "accounts": [
        {
          "name": "tournament",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  111,
                  117,
                  114,
                  110,
                  97,
                  109,
                  101,
                  110,
                  116
                ]
              },
              {
                "kind": "account",
                "path": "tournament.tournament_id",
                "account": "tournament"
              }
            ]
          }
        },
        {
          "name": "playerProfile",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  112,
                  108,
                  97,
                  121,
                  101,
                  114
                ]
              },
              {
                "kind": "account",
                "path": "tournament.tournament_id",
                "account": "tournament"
              },
              {
                "kind": "account",
                "path": "player"
              }
            ]
          }
        },
        {
          "name": "player",
          "writable": true,
          "signer": true
        }
      ],
      "args": [
        {
          "name": "amount",
          "type": "u64"
        },
        {
          "name": "proof",
          "type": {
            "vec": {
              "array": [
                "u8",
                32
              ]
            }
          }
        }
      ]
    },
    {
      "name": "claimXshortfall",
      "discriminator": [
        174,
        193,
        47,
        77,
        48,
        221,
        249,
        80
      ],
      "accounts": [
        {
          "name": "pool",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "poolShortfall",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108,
                  95,
                  115,
                  104,
                  111,
                  114,
                  116,
                  102,
                  97,
                  108,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "matchShortfall",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  109,
                  97,
                  116,
                  99,
                  104,
                  95,
                  115,
                  104,
                  111,
                  114,
                  116,
                  102,
                  97,
                  108,
                  108
                ]
              },
              {
                "kind": "account",
                "path": "match_shortfall.match_id",
                "account": "xMatchShortfall"
              }
            ]
          }
        },
        {
          "name": "player",
          "writable": true
        }
      ],
      "args": []
    },
    {
      "name": "closeGame",
      "discriminator": [
        237,
        236,
        157,
        201,
        253,
        20,
        248,
        67
      ],
      "accounts": [
        {
          "name": "game",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  97,
                  109,
                  101
                ]
              },
              {
                "kind": "account",
                "path": "game.game_id",
                "account": "game"
              }
            ]
          }
        },
        {
          "name": "caller",
          "writable": true,
          "signer": true
        }
      ],
      "args": []
    },
    {
      "name": "closePlayerSession",
      "discriminator": [
        71,
        20,
        190,
        152,
        125,
        164,
        158,
        29
      ],
      "accounts": [
        {
          "name": "sessionAuthority",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  97,
                  109,
                  101,
                  95,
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
                "path": "player"
              },
              {
                "kind": "account",
                "path": "sessionKey"
              }
            ]
          }
        },
        {
          "name": "player",
          "writable": true,
          "signer": true
        },
        {
          "name": "sessionKey"
        }
      ],
      "args": []
    },
    {
      "name": "closeSessionByDelegate",
      "discriminator": [
        84,
        16,
        164,
        152,
        197,
        147,
        185,
        53
      ],
      "accounts": [
        {
          "name": "sessionAuthority",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  97,
                  109,
                  101,
                  95,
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
                "path": "session_authority.player",
                "account": "sessionAuthority"
              },
              {
                "kind": "account",
                "path": "sessionSigner"
              }
            ]
          }
        },
        {
          "name": "sessionSigner",
          "writable": true,
          "signer": true
        }
      ],
      "args": []
    },
    {
      "name": "closeXmatch",
      "discriminator": [
        89,
        82,
        105,
        191,
        208,
        158,
        183,
        160
      ],
      "accounts": [
        {
          "name": "xmatch",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  109,
                  97,
                  116,
                  99,
                  104
                ]
              },
              {
                "kind": "account",
                "path": "xmatch.match_id",
                "account": "xChainMatch"
              }
            ]
          }
        },
        {
          "name": "player",
          "writable": true
        }
      ],
      "args": []
    },
    {
      "name": "closeXmatchShortfall",
      "discriminator": [
        21,
        121,
        225,
        205,
        226,
        29,
        56,
        135
      ],
      "accounts": [
        {
          "name": "matchShortfall",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  109,
                  97,
                  116,
                  99,
                  104,
                  95,
                  115,
                  104,
                  111,
                  114,
                  116,
                  102,
                  97,
                  108,
                  108
                ]
              },
              {
                "kind": "account",
                "path": "match_shortfall.match_id",
                "account": "xMatchShortfall"
              }
            ]
          }
        },
        {
          "name": "pool",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "operator",
          "writable": true
        }
      ],
      "args": []
    },
    {
      "name": "commitGuess",
      "discriminator": [
        116,
        86,
        218,
        54,
        77,
        153,
        60,
        230
      ],
      "accounts": [
        {
          "name": "game",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  97,
                  109,
                  101
                ]
              },
              {
                "kind": "account",
                "path": "game.game_id",
                "account": "game"
              }
            ]
          }
        },
        {
          "name": "player",
          "signer": true
        }
      ],
      "args": [
        {
          "name": "commitment",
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
      "name": "commitGuessSession",
      "discriminator": [
        250,
        149,
        250,
        122,
        14,
        69,
        157,
        127
      ],
      "accounts": [
        {
          "name": "game",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  97,
                  109,
                  101
                ]
              },
              {
                "kind": "account",
                "path": "game.game_id",
                "account": "game"
              }
            ]
          }
        },
        {
          "name": "player"
        },
        {
          "name": "sessionAuthority",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  97,
                  109,
                  101,
                  95,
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
                "path": "player"
              },
              {
                "kind": "account",
                "path": "sessionSigner"
              }
            ]
          }
        },
        {
          "name": "sessionSigner",
          "signer": true
        }
      ],
      "args": [
        {
          "name": "commitment",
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
      "name": "createGame",
      "discriminator": [
        124,
        69,
        75,
        66,
        184,
        220,
        72,
        206
      ],
      "accounts": [
        {
          "name": "game",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  97,
                  109,
                  101
                ]
              },
              {
                "kind": "account",
                "path": "game_counter.count",
                "account": "gameCounter"
              }
            ]
          }
        },
        {
          "name": "gameCounter",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  97,
                  109,
                  101,
                  95,
                  99,
                  111,
                  117,
                  110,
                  116,
                  101,
                  114
                ]
              }
            ]
          }
        },
        {
          "name": "playerProfile",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  112,
                  108,
                  97,
                  121,
                  101,
                  114
                ]
              },
              {
                "kind": "account",
                "path": "tournament.tournament_id",
                "account": "tournament"
              },
              {
                "kind": "account",
                "path": "player"
              }
            ]
          }
        },
        {
          "name": "escrow",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  101,
                  115,
                  99,
                  114,
                  111,
                  119
                ]
              },
              {
                "kind": "account",
                "path": "tournament.tournament_id",
                "account": "tournament"
              },
              {
                "kind": "account",
                "path": "player"
              }
            ]
          }
        },
        {
          "name": "tournament",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  111,
                  117,
                  114,
                  110,
                  97,
                  109,
                  101,
                  110,
                  116
                ]
              },
              {
                "kind": "account",
                "path": "tournament.tournament_id",
                "account": "tournament"
              }
            ]
          }
        },
        {
          "name": "globalConfig",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
                ]
              }
            ]
          }
        },
        {
          "name": "matchmaker",
          "signer": true
        },
        {
          "name": "player",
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
          "name": "stakeLamports",
          "type": "u64"
        },
        {
          "name": "matchupCommitment",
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
      "name": "createGameSession",
      "discriminator": [
        130,
        34,
        251,
        80,
        77,
        159,
        113,
        224
      ],
      "accounts": [
        {
          "name": "game",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  97,
                  109,
                  101
                ]
              },
              {
                "kind": "account",
                "path": "game_counter.count",
                "account": "gameCounter"
              }
            ]
          }
        },
        {
          "name": "gameCounter",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  97,
                  109,
                  101,
                  95,
                  99,
                  111,
                  117,
                  110,
                  116,
                  101,
                  114
                ]
              }
            ]
          }
        },
        {
          "name": "playerProfile",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  112,
                  108,
                  97,
                  121,
                  101,
                  114
                ]
              },
              {
                "kind": "account",
                "path": "tournament.tournament_id",
                "account": "tournament"
              },
              {
                "kind": "account",
                "path": "player"
              }
            ]
          }
        },
        {
          "name": "escrow",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  101,
                  115,
                  99,
                  114,
                  111,
                  119
                ]
              },
              {
                "kind": "account",
                "path": "tournament.tournament_id",
                "account": "tournament"
              },
              {
                "kind": "account",
                "path": "player"
              }
            ]
          }
        },
        {
          "name": "tournament",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  111,
                  117,
                  114,
                  110,
                  97,
                  109,
                  101,
                  110,
                  116
                ]
              },
              {
                "kind": "account",
                "path": "tournament.tournament_id",
                "account": "tournament"
              }
            ]
          }
        },
        {
          "name": "globalConfig",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
                ]
              }
            ]
          }
        },
        {
          "name": "matchmaker",
          "signer": true
        },
        {
          "name": "player"
        },
        {
          "name": "sessionAuthority",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  97,
                  109,
                  101,
                  95,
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
                "path": "player"
              },
              {
                "kind": "account",
                "path": "sessionSigner"
              }
            ]
          }
        },
        {
          "name": "sessionSigner",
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
          "name": "stakeLamports",
          "type": "u64"
        },
        {
          "name": "matchupCommitment",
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
      "name": "createPlayerSession",
      "discriminator": [
        246,
        143,
        125,
        132,
        223,
        76,
        77,
        177
      ],
      "accounts": [
        {
          "name": "sessionAuthority",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  97,
                  109,
                  101,
                  95,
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
                "path": "player"
              },
              {
                "kind": "account",
                "path": "sessionKey"
              }
            ]
          }
        },
        {
          "name": "player",
          "writable": true,
          "signer": true
        },
        {
          "name": "sessionKey"
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": []
    },
    {
      "name": "createTournament",
      "discriminator": [
        158,
        137,
        233,
        231,
        73,
        132,
        191,
        68
      ],
      "accounts": [
        {
          "name": "tournament",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  111,
                  117,
                  114,
                  110,
                  97,
                  109,
                  101,
                  110,
                  116
                ]
              },
              {
                "kind": "arg",
                "path": "tournamentId"
              }
            ]
          }
        },
        {
          "name": "globalConfig",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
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
          "name": "tournamentId",
          "type": "u64"
        },
        {
          "name": "startTime",
          "type": "i64"
        },
        {
          "name": "endTime",
          "type": "i64"
        }
      ]
    },
    {
      "name": "createXmatch",
      "discriminator": [
        123,
        175,
        124,
        99,
        101,
        87,
        143,
        136
      ],
      "accounts": [
        {
          "name": "xmatch",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  109,
                  97,
                  116,
                  99,
                  104
                ]
              },
              {
                "kind": "arg",
                "path": "matchId"
              }
            ]
          }
        },
        {
          "name": "globalConfig",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
                ]
              }
            ]
          }
        },
        {
          "name": "matchmaker",
          "signer": true
        },
        {
          "name": "player",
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
          "name": "matchId",
          "type": {
            "array": [
              "u8",
              32
            ]
          }
        },
        {
          "name": "args",
          "type": {
            "defined": {
              "name": "createXMatchArgs"
            }
          }
        }
      ]
    },
    {
      "name": "depositStake",
      "discriminator": [
        160,
        167,
        9,
        220,
        74,
        243,
        228,
        43
      ],
      "accounts": [
        {
          "name": "escrow",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  101,
                  115,
                  99,
                  114,
                  111,
                  119
                ]
              },
              {
                "kind": "account",
                "path": "tournament.tournament_id",
                "account": "tournament"
              },
              {
                "kind": "account",
                "path": "player"
              }
            ]
          }
        },
        {
          "name": "tournament"
        },
        {
          "name": "player",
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
      "name": "depositStakeSession",
      "discriminator": [
        165,
        195,
        38,
        185,
        74,
        161,
        105,
        28
      ],
      "accounts": [
        {
          "name": "escrow",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  101,
                  115,
                  99,
                  114,
                  111,
                  119
                ]
              },
              {
                "kind": "account",
                "path": "tournament.tournament_id",
                "account": "tournament"
              },
              {
                "kind": "account",
                "path": "player"
              }
            ]
          }
        },
        {
          "name": "tournament"
        },
        {
          "name": "globalConfig",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
                ]
              }
            ]
          }
        },
        {
          "name": "player",
          "writable": true
        },
        {
          "name": "sessionAuthority",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  97,
                  109,
                  101,
                  95,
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
                "path": "player"
              },
              {
                "kind": "account",
                "path": "sessionSigner"
              }
            ]
          }
        },
        {
          "name": "sessionSigner",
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
      "name": "finalizeTournament",
      "discriminator": [
        205,
        30,
        149,
        11,
        108,
        122,
        120,
        11
      ],
      "accounts": [
        {
          "name": "tournament",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  111,
                  117,
                  114,
                  110,
                  97,
                  109,
                  101,
                  110,
                  116
                ]
              },
              {
                "kind": "account",
                "path": "tournament.tournament_id",
                "account": "tournament"
              }
            ]
          }
        },
        {
          "name": "globalConfig",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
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
          "name": "tournamentFinalization",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  111,
                  117,
                  114,
                  110,
                  97,
                  109,
                  101,
                  110,
                  116,
                  95,
                  102,
                  105,
                  110,
                  97,
                  108,
                  105,
                  122,
                  97,
                  116,
                  105,
                  111,
                  110
                ]
              },
              {
                "kind": "account",
                "path": "tournament.tournament_id",
                "account": "tournament"
              }
            ]
          }
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": [
        {
          "name": "merkleRoot",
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
      "name": "initXmatchShortfall",
      "discriminator": [
        190,
        73,
        221,
        165,
        207,
        153,
        140,
        104
      ],
      "accounts": [
        {
          "name": "xmatch",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  109,
                  97,
                  116,
                  99,
                  104
                ]
              },
              {
                "kind": "account",
                "path": "xmatch.match_id",
                "account": "xChainMatch"
              }
            ]
          }
        },
        {
          "name": "matchShortfall",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  109,
                  97,
                  116,
                  99,
                  104,
                  95,
                  115,
                  104,
                  111,
                  114,
                  116,
                  102,
                  97,
                  108,
                  108
                ]
              },
              {
                "kind": "account",
                "path": "xmatch.match_id",
                "account": "xChainMatch"
              }
            ]
          }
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
      "name": "initXpoolFundedCount",
      "discriminator": [
        237,
        15,
        201,
        188,
        4,
        200,
        32,
        165
      ],
      "accounts": [
        {
          "name": "pool",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "poolFundedCount",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108,
                  95,
                  102,
                  117,
                  110,
                  100,
                  101,
                  100,
                  95,
                  99,
                  111,
                  117,
                  110,
                  116
                ]
              }
            ]
          }
        },
        {
          "name": "globalConfig",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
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
      "args": []
    },
    {
      "name": "initXpoolShortfall",
      "discriminator": [
        50,
        133,
        193,
        184,
        144,
        216,
        205,
        92
      ],
      "accounts": [
        {
          "name": "pool",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "poolShortfall",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108,
                  95,
                  115,
                  104,
                  111,
                  114,
                  116,
                  102,
                  97,
                  108,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "globalConfig",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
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
          "name": "gameCounter",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  97,
                  109,
                  101,
                  95,
                  99,
                  111,
                  117,
                  110,
                  116,
                  101,
                  114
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
      "args": []
    },
    {
      "name": "initializeConfig",
      "discriminator": [
        208,
        127,
        21,
        1,
        194,
        190,
        196,
        70
      ],
      "accounts": [
        {
          "name": "globalConfig",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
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
          "name": "matchmaker"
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
          "name": "treasurySplitBps",
          "type": "u16"
        }
      ]
    },
    {
      "name": "initializeXpool",
      "discriminator": [
        100,
        223,
        73,
        78,
        245,
        69,
        45,
        66
      ],
      "accounts": [
        {
          "name": "pool",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "globalConfig",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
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
          "name": "operator",
          "type": "pubkey"
        },
        {
          "name": "operatorSigner",
          "type": {
            "array": [
              "u8",
              20
            ]
          }
        },
        {
          "name": "maxTrancheLamports",
          "type": "u64"
        },
        {
          "name": "maxClaimWindowSecs",
          "type": "u32"
        },
        {
          "name": "skewMarginSecs",
          "type": "u32"
        }
      ]
    },
    {
      "name": "initializeXpoolDailyWindow",
      "discriminator": [
        56,
        113,
        184,
        121,
        106,
        150,
        255,
        15
      ],
      "accounts": [
        {
          "name": "pool",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "dailyWindow",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108,
                  95,
                  100,
                  97,
                  105,
                  108,
                  121
                ]
              }
            ]
          }
        },
        {
          "name": "globalConfig",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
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
          "name": "dailyTrancheCap",
          "type": "u64"
        }
      ]
    },
    {
      "name": "joinGame",
      "discriminator": [
        107,
        112,
        18,
        38,
        56,
        173,
        60,
        128
      ],
      "accounts": [
        {
          "name": "game",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  97,
                  109,
                  101
                ]
              },
              {
                "kind": "account",
                "path": "game.game_id",
                "account": "game"
              }
            ]
          }
        },
        {
          "name": "playerProfile",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  112,
                  108,
                  97,
                  121,
                  101,
                  114
                ]
              },
              {
                "kind": "account",
                "path": "tournament.tournament_id",
                "account": "tournament"
              },
              {
                "kind": "account",
                "path": "player"
              }
            ]
          }
        },
        {
          "name": "escrow",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  101,
                  115,
                  99,
                  114,
                  111,
                  119
                ]
              },
              {
                "kind": "account",
                "path": "tournament.tournament_id",
                "account": "tournament"
              },
              {
                "kind": "account",
                "path": "player"
              }
            ]
          }
        },
        {
          "name": "tournament",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  111,
                  117,
                  114,
                  110,
                  97,
                  109,
                  101,
                  110,
                  116
                ]
              },
              {
                "kind": "account",
                "path": "game.tournament_id",
                "account": "game"
              }
            ]
          }
        },
        {
          "name": "globalConfig",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
                ]
              }
            ]
          }
        },
        {
          "name": "matchmaker",
          "signer": true
        },
        {
          "name": "player",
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
      "name": "joinGameSession",
      "discriminator": [
        247,
        94,
        51,
        88,
        130,
        132,
        135,
        152
      ],
      "accounts": [
        {
          "name": "game",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  97,
                  109,
                  101
                ]
              },
              {
                "kind": "account",
                "path": "game.game_id",
                "account": "game"
              }
            ]
          }
        },
        {
          "name": "playerProfile",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  112,
                  108,
                  97,
                  121,
                  101,
                  114
                ]
              },
              {
                "kind": "account",
                "path": "tournament.tournament_id",
                "account": "tournament"
              },
              {
                "kind": "account",
                "path": "player"
              }
            ]
          }
        },
        {
          "name": "escrow",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  101,
                  115,
                  99,
                  114,
                  111,
                  119
                ]
              },
              {
                "kind": "account",
                "path": "tournament.tournament_id",
                "account": "tournament"
              },
              {
                "kind": "account",
                "path": "player"
              }
            ]
          }
        },
        {
          "name": "tournament",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  111,
                  117,
                  114,
                  110,
                  97,
                  109,
                  101,
                  110,
                  116
                ]
              },
              {
                "kind": "account",
                "path": "game.tournament_id",
                "account": "game"
              }
            ]
          }
        },
        {
          "name": "globalConfig",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
                ]
              }
            ]
          }
        },
        {
          "name": "matchmaker",
          "signer": true
        },
        {
          "name": "player"
        },
        {
          "name": "sessionAuthority",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  97,
                  109,
                  101,
                  95,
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
                "path": "player"
              },
              {
                "kind": "account",
                "path": "sessionSigner"
              }
            ]
          }
        },
        {
          "name": "sessionSigner",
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
      "name": "lockXtranche",
      "discriminator": [
        251,
        188,
        147,
        114,
        170,
        44,
        196,
        99
      ],
      "accounts": [
        {
          "name": "xmatch",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  109,
                  97,
                  116,
                  99,
                  104
                ]
              },
              {
                "kind": "arg",
                "path": "cert.match_id"
              }
            ]
          }
        },
        {
          "name": "pool",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "dailyWindow",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108,
                  95,
                  100,
                  97,
                  105,
                  108,
                  121
                ]
              }
            ]
          }
        },
        {
          "name": "cranker",
          "writable": true,
          "signer": true
        },
        {
          "name": "poolShortfall",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108,
                  95,
                  115,
                  104,
                  111,
                  114,
                  116,
                  102,
                  97,
                  108,
                  108
                ]
              }
            ]
          }
        }
      ],
      "args": [
        {
          "name": "cert",
          "type": {
            "defined": {
              "name": "matchLiveCertArg"
            }
          }
        },
        {
          "name": "operatorSig",
          "type": {
            "array": [
              "u8",
              65
            ]
          }
        }
      ]
    },
    {
      "name": "migrateGlobalConfig",
      "discriminator": [
        207,
        52,
        247,
        7,
        1,
        230,
        228,
        147
      ],
      "accounts": [
        {
          "name": "globalConfig",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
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
      "name": "openXclaim",
      "discriminator": [
        15,
        161,
        204,
        56,
        9,
        104,
        194,
        15
      ],
      "accounts": [
        {
          "name": "xmatch",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  109,
                  97,
                  116,
                  99,
                  104
                ]
              },
              {
                "kind": "arg",
                "path": "cert.match_id"
              }
            ]
          }
        },
        {
          "name": "pool",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108
                ]
              }
            ]
          }
        }
      ],
      "args": [
        {
          "name": "cert",
          "type": {
            "defined": {
              "name": "matchLiveCertArg"
            }
          }
        },
        {
          "name": "cp",
          "type": {
            "defined": {
              "name": "checkpointArg"
            }
          }
        },
        {
          "name": "liveSigs",
          "type": {
            "array": [
              {
                "array": [
                  "u8",
                  65
                ]
              },
              3
            ]
          }
        },
        {
          "name": "cpSigs",
          "type": {
            "array": [
              {
                "array": [
                  "u8",
                  65
                ]
              },
              2
            ]
          }
        }
      ]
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
          "name": "globalConfig",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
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
      "name": "proveLocalEquivocation",
      "discriminator": [
        57,
        20,
        235,
        37,
        36,
        185,
        45,
        214
      ],
      "accounts": [
        {
          "name": "xmatch",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  109,
                  97,
                  116,
                  99,
                  104
                ]
              },
              {
                "kind": "arg",
                "path": "matchId"
              }
            ]
          }
        }
      ],
      "args": [
        {
          "name": "matchId",
          "type": {
            "array": [
              "u8",
              32
            ]
          }
        },
        {
          "name": "cpA",
          "type": {
            "defined": {
              "name": "checkpointArg"
            }
          }
        },
        {
          "name": "cpB",
          "type": {
            "defined": {
              "name": "checkpointArg"
            }
          }
        },
        {
          "name": "sigA",
          "type": {
            "array": [
              "u8",
              65
            ]
          }
        },
        {
          "name": "sigB",
          "type": {
            "array": [
              "u8",
              65
            ]
          }
        }
      ]
    },
    {
      "name": "refundPending",
      "discriminator": [
        70,
        207,
        125,
        172,
        197,
        218,
        120,
        112
      ],
      "accounts": [
        {
          "name": "game",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  97,
                  109,
                  101
                ]
              },
              {
                "kind": "account",
                "path": "game.game_id",
                "account": "game"
              }
            ]
          }
        },
        {
          "name": "playerOneWallet",
          "writable": true
        },
        {
          "name": "caller",
          "writable": true,
          "signer": true
        }
      ],
      "args": []
    },
    {
      "name": "refundXmatchNocert",
      "discriminator": [
        151,
        125,
        113,
        14,
        42,
        180,
        182,
        111
      ],
      "accounts": [
        {
          "name": "xmatch",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  109,
                  97,
                  116,
                  99,
                  104
                ]
              },
              {
                "kind": "account",
                "path": "xmatch.match_id",
                "account": "xChainMatch"
              }
            ]
          }
        },
        {
          "name": "player",
          "writable": true
        },
        {
          "name": "pool",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108
                ]
              }
            ]
          }
        }
      ],
      "args": []
    },
    {
      "name": "refundXmatchTimeout",
      "discriminator": [
        171,
        45,
        68,
        234,
        69,
        88,
        162,
        242
      ],
      "accounts": [
        {
          "name": "xmatch",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  109,
                  97,
                  116,
                  99,
                  104
                ]
              },
              {
                "kind": "account",
                "path": "xmatch.match_id",
                "account": "xChainMatch"
              }
            ]
          }
        },
        {
          "name": "pool",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "player",
          "writable": true
        }
      ],
      "args": []
    },
    {
      "name": "resolveTimeout",
      "discriminator": [
        149,
        55,
        89,
        144,
        121,
        143,
        48,
        210
      ],
      "accounts": [
        {
          "name": "game",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  97,
                  109,
                  101
                ]
              },
              {
                "kind": "account",
                "path": "game.game_id",
                "account": "game"
              }
            ]
          }
        },
        {
          "name": "p1Profile",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  112,
                  108,
                  97,
                  121,
                  101,
                  114
                ]
              },
              {
                "kind": "account",
                "path": "tournament.tournament_id",
                "account": "tournament"
              },
              {
                "kind": "account",
                "path": "game.player_one",
                "account": "game"
              }
            ]
          }
        },
        {
          "name": "p2Profile",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  112,
                  108,
                  97,
                  121,
                  101,
                  114
                ]
              },
              {
                "kind": "account",
                "path": "tournament.tournament_id",
                "account": "tournament"
              },
              {
                "kind": "account",
                "path": "game.player_two",
                "account": "game"
              }
            ]
          }
        },
        {
          "name": "tournament",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  111,
                  117,
                  114,
                  110,
                  97,
                  109,
                  101,
                  110,
                  116
                ]
              },
              {
                "kind": "account",
                "path": "game.tournament_id",
                "account": "game"
              }
            ]
          }
        },
        {
          "name": "globalConfig",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
                ]
              }
            ]
          }
        },
        {
          "name": "treasury",
          "writable": true
        },
        {
          "name": "playerOneWallet",
          "writable": true
        },
        {
          "name": "playerTwoWallet",
          "writable": true
        },
        {
          "name": "caller",
          "signer": true
        }
      ],
      "args": []
    },
    {
      "name": "revealGuess",
      "discriminator": [
        209,
        228,
        167,
        227,
        138,
        208,
        149,
        57
      ],
      "accounts": [
        {
          "name": "game",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  97,
                  109,
                  101
                ]
              },
              {
                "kind": "account",
                "path": "game.game_id",
                "account": "game"
              }
            ]
          }
        },
        {
          "name": "player",
          "signer": true
        },
        {
          "name": "p1Profile",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  112,
                  108,
                  97,
                  121,
                  101,
                  114
                ]
              },
              {
                "kind": "account",
                "path": "tournament.tournament_id",
                "account": "tournament"
              },
              {
                "kind": "account",
                "path": "game.player_one",
                "account": "game"
              }
            ]
          }
        },
        {
          "name": "p2Profile",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  112,
                  108,
                  97,
                  121,
                  101,
                  114
                ]
              },
              {
                "kind": "account",
                "path": "tournament.tournament_id",
                "account": "tournament"
              },
              {
                "kind": "account",
                "path": "game.player_two",
                "account": "game"
              }
            ]
          }
        },
        {
          "name": "tournament",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  111,
                  117,
                  114,
                  110,
                  97,
                  109,
                  101,
                  110,
                  116
                ]
              },
              {
                "kind": "account",
                "path": "game.tournament_id",
                "account": "game"
              }
            ]
          }
        },
        {
          "name": "globalConfig",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
                ]
              }
            ]
          }
        },
        {
          "name": "treasury",
          "writable": true
        },
        {
          "name": "playerOneWallet",
          "writable": true
        },
        {
          "name": "playerTwoWallet",
          "writable": true
        }
      ],
      "args": [
        {
          "name": "r",
          "type": {
            "array": [
              "u8",
              32
            ]
          }
        },
        {
          "name": "rMatchup",
          "type": {
            "option": {
              "array": [
                "u8",
                32
              ]
            }
          }
        }
      ]
    },
    {
      "name": "revealGuessSession",
      "discriminator": [
        33,
        255,
        161,
        50,
        125,
        126,
        132,
        197
      ],
      "accounts": [
        {
          "name": "game",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  97,
                  109,
                  101
                ]
              },
              {
                "kind": "account",
                "path": "game.game_id",
                "account": "game"
              }
            ]
          }
        },
        {
          "name": "player"
        },
        {
          "name": "sessionAuthority",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  97,
                  109,
                  101,
                  95,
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
                "path": "player"
              },
              {
                "kind": "account",
                "path": "sessionSigner"
              }
            ]
          }
        },
        {
          "name": "sessionSigner",
          "signer": true
        },
        {
          "name": "p1Profile",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  112,
                  108,
                  97,
                  121,
                  101,
                  114
                ]
              },
              {
                "kind": "account",
                "path": "tournament.tournament_id",
                "account": "tournament"
              },
              {
                "kind": "account",
                "path": "game.player_one",
                "account": "game"
              }
            ]
          }
        },
        {
          "name": "p2Profile",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  112,
                  108,
                  97,
                  121,
                  101,
                  114
                ]
              },
              {
                "kind": "account",
                "path": "tournament.tournament_id",
                "account": "tournament"
              },
              {
                "kind": "account",
                "path": "game.player_two",
                "account": "game"
              }
            ]
          }
        },
        {
          "name": "tournament",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  111,
                  117,
                  114,
                  110,
                  97,
                  109,
                  101,
                  110,
                  116
                ]
              },
              {
                "kind": "account",
                "path": "game.tournament_id",
                "account": "game"
              }
            ]
          }
        },
        {
          "name": "globalConfig",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
                ]
              }
            ]
          }
        },
        {
          "name": "treasury",
          "writable": true
        },
        {
          "name": "playerOneWallet",
          "writable": true
        },
        {
          "name": "playerTwoWallet",
          "writable": true
        }
      ],
      "args": [
        {
          "name": "r",
          "type": {
            "array": [
              "u8",
              32
            ]
          }
        },
        {
          "name": "rMatchup",
          "type": {
            "option": {
              "array": [
                "u8",
                32
              ]
            }
          }
        }
      ]
    },
    {
      "name": "setStakeLamports",
      "discriminator": [
        76,
        249,
        165,
        98,
        24,
        24,
        181,
        140
      ],
      "accounts": [
        {
          "name": "globalConfig",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
                ]
              }
            ]
          }
        },
        {
          "name": "authority",
          "signer": true,
          "relations": [
            "globalConfig"
          ]
        }
      ],
      "args": [
        {
          "name": "newStake",
          "type": "u64"
        }
      ]
    },
    {
      "name": "setXlockOperator",
      "discriminator": [
        183,
        226,
        82,
        10,
        168,
        103,
        126,
        58
      ],
      "accounts": [
        {
          "name": "pool",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "xlockOperator",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  108,
                  111,
                  99,
                  107,
                  95,
                  111,
                  112,
                  101,
                  114,
                  97,
                  116,
                  111,
                  114
                ]
              },
              {
                "kind": "account",
                "path": "pool"
              }
            ]
          }
        },
        {
          "name": "operator",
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
          "name": "lockOperator",
          "type": "pubkey"
        }
      ]
    },
    {
      "name": "setXpoolDailyCap",
      "discriminator": [
        139,
        52,
        90,
        13,
        101,
        154,
        146,
        249
      ],
      "accounts": [
        {
          "name": "pool",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "dailyWindow",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108,
                  95,
                  100,
                  97,
                  105,
                  108,
                  121
                ]
              }
            ]
          }
        },
        {
          "name": "operator",
          "signer": true
        }
      ],
      "args": [
        {
          "name": "dailyTrancheCap",
          "type": "u64"
        }
      ]
    },
    {
      "name": "settleXclaim",
      "discriminator": [
        217,
        87,
        189,
        58,
        156,
        153,
        141,
        144
      ],
      "accounts": [
        {
          "name": "xmatch",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  109,
                  97,
                  116,
                  99,
                  104
                ]
              },
              {
                "kind": "account",
                "path": "xmatch.match_id",
                "account": "xChainMatch"
              }
            ]
          }
        },
        {
          "name": "pool",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "tournament",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  111,
                  117,
                  114,
                  110,
                  97,
                  109,
                  101,
                  110,
                  116
                ]
              },
              {
                "kind": "account",
                "path": "xmatch.tournament_id",
                "account": "xChainMatch"
              }
            ]
          }
        },
        {
          "name": "playerProfile",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  112,
                  108,
                  97,
                  121,
                  101,
                  114
                ]
              },
              {
                "kind": "account",
                "path": "xmatch.tournament_id",
                "account": "xChainMatch"
              },
              {
                "kind": "account",
                "path": "xmatch.player",
                "account": "xChainMatch"
              }
            ]
          }
        },
        {
          "name": "globalConfig",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
                ]
              }
            ]
          }
        },
        {
          "name": "treasury",
          "writable": true
        },
        {
          "name": "player",
          "writable": true
        },
        {
          "name": "cranker",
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
      "name": "settleXmatch",
      "discriminator": [
        143,
        202,
        124,
        191,
        205,
        192,
        18,
        207
      ],
      "accounts": [
        {
          "name": "xmatch",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  109,
                  97,
                  116,
                  99,
                  104
                ]
              },
              {
                "kind": "arg",
                "path": "cert_no_a.match_id"
              }
            ]
          }
        },
        {
          "name": "pool",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "tournament",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  111,
                  117,
                  114,
                  110,
                  97,
                  109,
                  101,
                  110,
                  116
                ]
              },
              {
                "kind": "account",
                "path": "xmatch.tournament_id",
                "account": "xChainMatch"
              }
            ]
          }
        },
        {
          "name": "playerProfile",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  112,
                  108,
                  97,
                  121,
                  101,
                  114
                ]
              },
              {
                "kind": "account",
                "path": "xmatch.tournament_id",
                "account": "xChainMatch"
              },
              {
                "kind": "account",
                "path": "xmatch.player",
                "account": "xChainMatch"
              }
            ]
          }
        },
        {
          "name": "globalConfig",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
                ]
              }
            ]
          }
        },
        {
          "name": "treasury",
          "writable": true
        },
        {
          "name": "player",
          "writable": true
        },
        {
          "name": "cranker",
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
          "name": "certNoA",
          "type": {
            "defined": {
              "name": "matchLiveCertNoA"
            }
          }
        },
        {
          "name": "outcome",
          "type": {
            "defined": {
              "name": "outcomeCertArg"
            }
          }
        },
        {
          "name": "liveSigs",
          "type": {
            "array": [
              {
                "array": [
                  "u8",
                  65
                ]
              },
              3
            ]
          }
        },
        {
          "name": "ocSigs",
          "type": {
            "array": [
              {
                "array": [
                  "u8",
                  65
                ]
              },
              3
            ]
          }
        }
      ]
    },
    {
      "name": "submitEquivocationProof",
      "discriminator": [
        77,
        177,
        71,
        33,
        100,
        111,
        192,
        103
      ],
      "accounts": [
        {
          "name": "xmatch",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  109,
                  97,
                  116,
                  99,
                  104
                ]
              },
              {
                "kind": "arg",
                "path": "cert.match_id"
              }
            ]
          }
        },
        {
          "name": "pool",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108
                ]
              }
            ]
          }
        }
      ],
      "args": [
        {
          "name": "cert",
          "type": {
            "defined": {
              "name": "matchLiveCertArg"
            }
          }
        },
        {
          "name": "cpA",
          "type": {
            "defined": {
              "name": "checkpointArg"
            }
          }
        },
        {
          "name": "cpB",
          "type": {
            "defined": {
              "name": "checkpointArg"
            }
          }
        },
        {
          "name": "sigA",
          "type": {
            "array": [
              "u8",
              65
            ]
          }
        },
        {
          "name": "sigB",
          "type": {
            "array": [
              "u8",
              65
            ]
          }
        }
      ]
    },
    {
      "name": "supersedeXclaim",
      "discriminator": [
        248,
        228,
        150,
        207,
        177,
        83,
        19,
        0
      ],
      "accounts": [
        {
          "name": "xmatch",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  109,
                  97,
                  116,
                  99,
                  104
                ]
              },
              {
                "kind": "arg",
                "path": "cert.match_id"
              }
            ]
          }
        }
      ],
      "args": [
        {
          "name": "cert",
          "type": {
            "defined": {
              "name": "matchLiveCertArg"
            }
          }
        },
        {
          "name": "cp",
          "type": {
            "defined": {
              "name": "checkpointArg"
            }
          }
        },
        {
          "name": "cpSigs",
          "type": {
            "array": [
              {
                "array": [
                  "u8",
                  65
                ]
              },
              2
            ]
          }
        }
      ]
    },
    {
      "name": "sweepUnclaimedToNext",
      "discriminator": [
        181,
        185,
        22,
        176,
        116,
        21,
        237,
        142
      ],
      "accounts": [
        {
          "name": "srcTournament",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  111,
                  117,
                  114,
                  110,
                  97,
                  109,
                  101,
                  110,
                  116
                ]
              },
              {
                "kind": "account",
                "path": "src_tournament.tournament_id",
                "account": "tournament"
              }
            ]
          }
        },
        {
          "name": "destTournament",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  111,
                  117,
                  114,
                  110,
                  97,
                  109,
                  101,
                  110,
                  116
                ]
              },
              {
                "kind": "account",
                "path": "dest_tournament.tournament_id",
                "account": "tournament"
              }
            ]
          }
        },
        {
          "name": "globalConfig",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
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
          "name": "srcFinalization",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  111,
                  117,
                  114,
                  110,
                  97,
                  109,
                  101,
                  110,
                  116,
                  95,
                  102,
                  105,
                  110,
                  97,
                  108,
                  105,
                  122,
                  97,
                  116,
                  105,
                  111,
                  110
                ]
              },
              {
                "kind": "account",
                "path": "src_tournament.tournament_id",
                "account": "tournament"
              }
            ]
          }
        }
      ],
      "args": []
    },
    {
      "name": "updateConfig",
      "discriminator": [
        29,
        158,
        252,
        191,
        10,
        83,
        219,
        99
      ],
      "accounts": [
        {
          "name": "globalConfig",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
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
          "name": "treasurySplitBps",
          "type": "u16"
        },
        {
          "name": "treasury",
          "type": "pubkey"
        },
        {
          "name": "matchmaker",
          "type": "pubkey"
        },
        {
          "name": "newAuthority",
          "type": "pubkey"
        }
      ]
    },
    {
      "name": "updateXpoolConfig",
      "discriminator": [
        44,
        87,
        186,
        88,
        78,
        148,
        198,
        239
      ],
      "accounts": [
        {
          "name": "pool",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "globalConfig",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  103,
                  108,
                  111,
                  98,
                  97,
                  108,
                  95,
                  99,
                  111,
                  110,
                  102,
                  105,
                  103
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
          "name": "poolShortfall",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108,
                  95,
                  115,
                  104,
                  111,
                  114,
                  116,
                  102,
                  97,
                  108,
                  108
                ]
              }
            ]
          }
        }
      ],
      "args": [
        {
          "name": "operator",
          "type": "pubkey"
        },
        {
          "name": "operatorSigner",
          "type": {
            "array": [
              "u8",
              20
            ]
          }
        },
        {
          "name": "maxTrancheLamports",
          "type": "u64"
        },
        {
          "name": "maxClaimWindowSecs",
          "type": "u32"
        },
        {
          "name": "skewMarginSecs",
          "type": "u32"
        }
      ]
    },
    {
      "name": "withdrawStake",
      "discriminator": [
        153,
        8,
        22,
        138,
        105,
        176,
        87,
        66
      ],
      "accounts": [
        {
          "name": "escrow",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  101,
                  115,
                  99,
                  114,
                  111,
                  119
                ]
              },
              {
                "kind": "account",
                "path": "escrow.tournament_id",
                "account": "stakeEscrow"
              },
              {
                "kind": "account",
                "path": "player"
              }
            ]
          }
        },
        {
          "name": "player",
          "writable": true,
          "signer": true,
          "relations": [
            "escrow"
          ]
        }
      ],
      "args": []
    },
    {
      "name": "xpoolDeposit",
      "discriminator": [
        110,
        14,
        7,
        35,
        110,
        0,
        226,
        67
      ],
      "accounts": [
        {
          "name": "pool",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "funder",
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
          "name": "amount",
          "type": "u64"
        }
      ]
    },
    {
      "name": "xpoolWithdraw",
      "discriminator": [
        225,
        201,
        161,
        86,
        205,
        234,
        61,
        231
      ],
      "accounts": [
        {
          "name": "pool",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108
                ]
              }
            ]
          }
        },
        {
          "name": "operator",
          "writable": true,
          "signer": true
        },
        {
          "name": "poolShortfall",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  120,
                  112,
                  111,
                  111,
                  108,
                  95,
                  115,
                  104,
                  111,
                  114,
                  116,
                  102,
                  97,
                  108,
                  108
                ]
              }
            ]
          }
        }
      ],
      "args": [
        {
          "name": "amount",
          "type": "u64"
        }
      ]
    }
  ],
  "accounts": [
    {
      "name": "game",
      "discriminator": [
        27,
        90,
        166,
        125,
        74,
        100,
        121,
        18
      ]
    },
    {
      "name": "gameCounter",
      "discriminator": [
        117,
        67,
        148,
        185,
        138,
        194,
        249,
        87
      ]
    },
    {
      "name": "globalConfig",
      "discriminator": [
        149,
        8,
        156,
        202,
        160,
        252,
        176,
        217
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
      "name": "playerProfile",
      "discriminator": [
        82,
        226,
        99,
        87,
        164,
        130,
        181,
        80
      ]
    },
    {
      "name": "sessionAuthority",
      "discriminator": [
        48,
        9,
        30,
        120,
        134,
        35,
        172,
        170
      ]
    },
    {
      "name": "stakeEscrow",
      "discriminator": [
        115,
        173,
        53,
        77,
        43,
        219,
        85,
        124
      ]
    },
    {
      "name": "tournament",
      "discriminator": [
        175,
        139,
        119,
        242,
        115,
        194,
        57,
        92
      ]
    },
    {
      "name": "tournamentFinalization",
      "discriminator": [
        36,
        154,
        45,
        141,
        90,
        27,
        244,
        139
      ]
    },
    {
      "name": "xChainMatch",
      "discriminator": [
        54,
        197,
        96,
        54,
        83,
        217,
        157,
        191
      ]
    },
    {
      "name": "xLockOperator",
      "discriminator": [
        159,
        175,
        255,
        181,
        30,
        21,
        232,
        49
      ]
    },
    {
      "name": "xMatchShortfall",
      "discriminator": [
        103,
        158,
        70,
        23,
        238,
        209,
        196,
        41
      ]
    },
    {
      "name": "xPayoutPool",
      "discriminator": [
        78,
        40,
        163,
        89,
        47,
        91,
        90,
        182
      ]
    },
    {
      "name": "xPoolDailyWindow",
      "discriminator": [
        227,
        118,
        80,
        139,
        187,
        63,
        166,
        27
      ]
    },
    {
      "name": "xPoolFundedCount",
      "discriminator": [
        13,
        33,
        61,
        177,
        202,
        81,
        99,
        12
      ]
    },
    {
      "name": "xPoolShortfall",
      "discriminator": [
        236,
        18,
        125,
        61,
        107,
        100,
        7,
        167
      ]
    }
  ],
  "events": [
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
      "name": "configUpdated",
      "discriminator": [
        40,
        241,
        230,
        122,
        11,
        19,
        198,
        194
      ]
    },
    {
      "name": "gameCancelled",
      "discriminator": [
        113,
        20,
        200,
        104,
        76,
        35,
        9,
        241
      ]
    },
    {
      "name": "gameCreated",
      "discriminator": [
        218,
        25,
        150,
        94,
        177,
        112,
        96,
        2
      ]
    },
    {
      "name": "gameResolved",
      "discriminator": [
        145,
        78,
        127,
        55,
        138,
        225,
        142,
        124
      ]
    },
    {
      "name": "gameStarted",
      "discriminator": [
        222,
        247,
        78,
        255,
        61,
        184,
        156,
        41
      ]
    },
    {
      "name": "guessCommitted",
      "discriminator": [
        174,
        25,
        105,
        114,
        240,
        123,
        51,
        187
      ]
    },
    {
      "name": "guessRevealed",
      "discriminator": [
        128,
        133,
        199,
        174,
        53,
        25,
        192,
        97
      ]
    },
    {
      "name": "rewardClaimed",
      "discriminator": [
        49,
        28,
        87,
        84,
        158,
        48,
        229,
        175
      ]
    },
    {
      "name": "sessionClosed",
      "discriminator": [
        57,
        237,
        11,
        243,
        194,
        34,
        120,
        27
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
      "name": "stakeConfigured",
      "discriminator": [
        33,
        182,
        14,
        68,
        141,
        57,
        14,
        197
      ]
    },
    {
      "name": "stakeDeposited",
      "discriminator": [
        69,
        152,
        144,
        109,
        232,
        34,
        225,
        19
      ]
    },
    {
      "name": "stakeWithdrawn",
      "discriminator": [
        33,
        120,
        159,
        58,
        140,
        255,
        174,
        79
      ]
    },
    {
      "name": "timeoutSlash",
      "discriminator": [
        92,
        134,
        243,
        150,
        210,
        236,
        191,
        12
      ]
    },
    {
      "name": "tournamentCreated",
      "discriminator": [
        102,
        32,
        240,
        45,
        52,
        64,
        97,
        0
      ]
    },
    {
      "name": "tournamentFinalized",
      "discriminator": [
        34,
        61,
        238,
        26,
        68,
        54,
        253,
        144
      ]
    },
    {
      "name": "unclaimedSwept",
      "discriminator": [
        20,
        92,
        19,
        237,
        135,
        103,
        255,
        168
      ]
    },
    {
      "name": "xClaimOpened",
      "discriminator": [
        131,
        228,
        172,
        36,
        173,
        65,
        72,
        14
      ]
    },
    {
      "name": "xClaimSuperseded",
      "discriminator": [
        53,
        49,
        110,
        44,
        213,
        203,
        99,
        15
      ]
    },
    {
      "name": "xEquivocationProven",
      "discriminator": [
        13,
        130,
        157,
        206,
        86,
        165,
        243,
        226
      ]
    },
    {
      "name": "xLocalEquivocationProven",
      "discriminator": [
        140,
        113,
        104,
        158,
        24,
        7,
        144,
        217
      ]
    },
    {
      "name": "xLockOperatorUpdated",
      "discriminator": [
        228,
        185,
        93,
        192,
        148,
        130,
        21,
        225
      ]
    },
    {
      "name": "xMatchCreated",
      "discriminator": [
        138,
        194,
        96,
        86,
        81,
        146,
        243,
        65
      ]
    },
    {
      "name": "xMatchRefunded",
      "discriminator": [
        146,
        208,
        173,
        69,
        81,
        34,
        154,
        223
      ]
    },
    {
      "name": "xMatchSettled",
      "discriminator": [
        222,
        178,
        153,
        230,
        99,
        150,
        152,
        100
      ]
    },
    {
      "name": "xMirrorLockClamped",
      "discriminator": [
        145,
        141,
        105,
        73,
        135,
        158,
        88,
        152
      ]
    },
    {
      "name": "xPoolConfigUpdated",
      "discriminator": [
        79,
        8,
        103,
        121,
        62,
        79,
        247,
        102
      ]
    },
    {
      "name": "xPoolDailyCapUpdated",
      "discriminator": [
        126,
        157,
        16,
        50,
        20,
        87,
        191,
        182
      ]
    },
    {
      "name": "xPoolDeposited",
      "discriminator": [
        13,
        187,
        192,
        177,
        229,
        177,
        5,
        207
      ]
    },
    {
      "name": "xPoolWithdrawn",
      "discriminator": [
        208,
        66,
        138,
        228,
        180,
        109,
        42,
        103
      ]
    },
    {
      "name": "xShortfallClaimed",
      "discriminator": [
        205,
        5,
        201,
        221,
        134,
        236,
        200,
        11
      ]
    },
    {
      "name": "xShortfallRecorded",
      "discriminator": [
        43,
        229,
        149,
        108,
        142,
        133,
        140,
        212
      ]
    },
    {
      "name": "xTrancheLocked",
      "discriminator": [
        156,
        55,
        163,
        65,
        177,
        70,
        20,
        43
      ]
    }
  ],
  "errors": [
    {
      "code": 6000,
      "name": "invalidGameState",
      "msg": "Invalid game state for this instruction"
    },
    {
      "code": 6001,
      "name": "notAParticipant",
      "msg": "Player is not a participant in this game"
    },
    {
      "code": 6002,
      "name": "alreadyCommitted",
      "msg": "Player has already committed a guess"
    },
    {
      "code": 6003,
      "name": "alreadyRevealed",
      "msg": "Player has already revealed a guess"
    },
    {
      "code": 6004,
      "name": "alreadyClaimed",
      "msg": "Player has already claimed their reward"
    },
    {
      "code": 6005,
      "name": "cannotJoinOwnGame",
      "msg": "Cannot join your own game"
    },
    {
      "code": 6006,
      "name": "stakeMismatch",
      "msg": "Stake amount does not match the game's required stake"
    },
    {
      "code": 6007,
      "name": "commitmentMismatch",
      "msg": "Commitment hash mismatch on reveal"
    },
    {
      "code": 6008,
      "name": "invalidGuessValue",
      "msg": "Revealed guess is not a valid value (must be 0 or 1)"
    },
    {
      "code": 6009,
      "name": "timeoutNotElapsed",
      "msg": "Timeout has not elapsed yet"
    },
    {
      "code": 6010,
      "name": "invalidTournamentTimes",
      "msg": "Tournament end_time must be after start_time"
    },
    {
      "code": 6011,
      "name": "tournamentNotEnded",
      "msg": "Tournament has not ended yet"
    },
    {
      "code": 6012,
      "name": "tournamentNotFinalized",
      "msg": "Tournament must be finalized before rewards can be claimed"
    },
    {
      "code": 6013,
      "name": "emptyPrizePool",
      "msg": "Tournament prize pool is empty"
    },
    {
      "code": 6014,
      "name": "outsideTournamentWindow",
      "msg": "Game is outside the tournament window"
    },
    {
      "code": 6015,
      "name": "profileTournamentMismatch",
      "msg": "Player profile does not belong to this tournament"
    },
    {
      "code": 6016,
      "name": "belowMinimumGames",
      "msg": "Player has not played enough games to claim a reward (minimum 5)"
    },
    {
      "code": 6017,
      "name": "arithmeticOverflow",
      "msg": "Arithmetic overflow"
    },
    {
      "code": 6018,
      "name": "tooManyAccounts",
      "msg": "Too many accounts passed to finalize_tournament (maximum 30)"
    },
    {
      "code": 6019,
      "name": "escrowAlreadyConsumed",
      "msg": "Escrow has already been consumed by a game"
    },
    {
      "code": 6020,
      "name": "escrowInvalid",
      "msg": "Escrow is not valid for this game (wrong player, tournament, or amount)"
    },
    {
      "code": 6021,
      "name": "sessionExpired",
      "msg": "Session has expired"
    },
    {
      "code": 6022,
      "name": "sessionPlayerMismatch",
      "msg": "Session authority does not match the player"
    },
    {
      "code": 6023,
      "name": "sessionSignerMismatch",
      "msg": "Session signer does not match the session key"
    },
    {
      "code": 6024,
      "name": "notAuthority",
      "msg": "Caller is not the GlobalConfig authority"
    },
    {
      "code": 6025,
      "name": "notMatchmaker",
      "msg": "Caller is not the authorized matchmaker"
    },
    {
      "code": 6026,
      "name": "invalidTreasurySplitBps",
      "msg": "Treasury split basis points out of bounds [2000, 8000]"
    },
    {
      "code": 6027,
      "name": "invalidMerkleProof",
      "msg": "Merkle proof verification failed"
    },
    {
      "code": 6028,
      "name": "merkleProofTooLong",
      "msg": "Merkle proof exceeds maximum depth (20 levels)"
    },
    {
      "code": 6029,
      "name": "insufficientLamports",
      "msg": "Source account has insufficient lamports for transfer"
    },
    {
      "code": 6030,
      "name": "unclaimedGracePeriodNotElapsed",
      "msg": "Unclaimed grace period has not elapsed (T+90 days from end_time)"
    },
    {
      "code": 6031,
      "name": "destTournamentInvalid",
      "msg": "Destination tournament is invalid (same as source, finalized, or outside its active window)"
    },
    {
      "code": 6032,
      "name": "rMatchupMismatch",
      "msg": "r_matchup must not be passed once the matchup type is already revealed in the Game account"
    },
    {
      "code": 6033,
      "name": "xInvalidStatus",
      "msg": "Cross-chain match is in the wrong status for this instruction"
    },
    {
      "code": 6034,
      "name": "xCertMismatch",
      "msg": "Certificate terms do not match the recorded escrow state"
    },
    {
      "code": 6035,
      "name": "xBadSignature",
      "msg": "Certificate signature did not recover the expected signer"
    },
    {
      "code": 6036,
      "name": "xStaleQuote",
      "msg": "Rate quote is stale relative to the tranche lock"
    },
    {
      "code": 6037,
      "name": "xDeadlineNotReached",
      "msg": "Deadline has not been reached yet"
    },
    {
      "code": 6038,
      "name": "xDeadlinePassed",
      "msg": "Deadline has already passed"
    },
    {
      "code": 6039,
      "name": "xPoolInsufficient",
      "msg": "Payout pool has insufficient free balance"
    },
    {
      "code": 6040,
      "name": "xTrancheTooLarge",
      "msg": "Tranche exceeds the configured maximum"
    },
    {
      "code": 6041,
      "name": "xBadConfig",
      "msg": "Cross-chain configuration is invalid"
    },
    {
      "code": 6042,
      "name": "xBadOutcome",
      "msg": "Outcome kind is not valid for this settlement path"
    },
    {
      "code": 6043,
      "name": "invalidTreasury",
      "msg": "Treasury must not be the zero pubkey"
    },
    {
      "code": 6044,
      "name": "tournamentEndsInPast",
      "msg": "Tournament end_time must be in the future"
    },
    {
      "code": 6045,
      "name": "xShortfallOutstanding",
      "msg": "Outstanding mirror-lock shortfall blocks pool withdrawal"
    },
    {
      "code": 6046,
      "name": "xNothingToClaim",
      "msg": "No owed mirror-lock shortfall available to claim"
    },
    {
      "code": 6047,
      "name": "authorityTransferRequiresTwoStep",
      "msg": "Authority transfer requires 2-step propose_authority + accept_authority"
    },
    {
      "code": 6048,
      "name": "invalidConfigSeparation",
      "msg": "Key-separation or non-executable validation failed for protocol config"
    }
  ],
  "types": [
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
      "name": "certLegArg",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "chainTag",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "contract",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "player",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "sessionKey",
            "type": {
              "array": [
                "u8",
                20
              ]
            }
          },
          {
            "name": "stake",
            "type": "u128"
          },
          {
            "name": "tranche",
            "type": "u128"
          }
        ]
      }
    },
    {
      "name": "checkpointArg",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "matchLiveDigest",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "stepCount",
            "type": "u8"
          },
          {
            "name": "p1Commit",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "p2Commit",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "p1Guess",
            "type": "u8"
          },
          {
            "name": "p2Guess",
            "type": "u8"
          },
          {
            "name": "firstCommitter",
            "type": "u8"
          },
          {
            "name": "matchupType",
            "type": "u8"
          },
          {
            "name": "transcriptHash",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "rMatchup",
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
      "name": "configUpdated",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "authority",
            "type": "pubkey"
          },
          {
            "name": "treasurySplitBps",
            "type": "u16"
          }
        ]
      }
    },
    {
      "name": "createXMatchArgs",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "tournamentId",
            "type": "u64"
          },
          {
            "name": "playerIsP1",
            "type": "bool"
          },
          {
            "name": "sessionKey",
            "type": {
              "array": [
                "u8",
                20
              ]
            }
          },
          {
            "name": "counterSessionKey",
            "type": {
              "array": [
                "u8",
                20
              ]
            }
          },
          {
            "name": "stakeLamports",
            "type": "u64"
          },
          {
            "name": "fundDeadline",
            "type": "i64"
          },
          {
            "name": "matchDeadline",
            "type": "i64"
          }
        ]
      }
    },
    {
      "name": "game",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "gameId",
            "type": "u64"
          },
          {
            "name": "tournamentId",
            "type": "u64"
          },
          {
            "name": "playerOne",
            "type": "pubkey"
          },
          {
            "name": "playerTwo",
            "type": "pubkey"
          },
          {
            "name": "state",
            "type": {
              "defined": {
                "name": "gameState"
              }
            }
          },
          {
            "name": "stakeLamports",
            "type": "u64"
          },
          {
            "name": "p1Commit",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "p2Commit",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "p1Guess",
            "type": "u8"
          },
          {
            "name": "p2Guess",
            "type": "u8"
          },
          {
            "name": "firstCommitter",
            "type": "u8"
          },
          {
            "name": "p1CommitSlot",
            "type": "u64"
          },
          {
            "name": "p2CommitSlot",
            "type": "u64"
          },
          {
            "name": "commitTimeoutSlots",
            "type": "u64"
          },
          {
            "name": "createdAt",
            "type": "i64"
          },
          {
            "name": "resolvedAt",
            "type": "i64"
          },
          {
            "name": "activatedAtSlot",
            "type": "u64"
          },
          {
            "name": "matchupCommitment",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "matchupType",
            "type": "u8"
          },
          {
            "name": "bump",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "gameCancelled",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "gameId",
            "type": "u64"
          },
          {
            "name": "playerOne",
            "type": "pubkey"
          },
          {
            "name": "refundLamports",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "gameCounter",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "count",
            "type": "u64"
          },
          {
            "name": "bump",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "gameCreated",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "gameId",
            "type": "u64"
          },
          {
            "name": "tournamentId",
            "type": "u64"
          },
          {
            "name": "playerOne",
            "type": "pubkey"
          },
          {
            "name": "stakeLamports",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "gameResolved",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "gameId",
            "type": "u64"
          },
          {
            "name": "p1Guess",
            "type": "u8"
          },
          {
            "name": "p2Guess",
            "type": "u8"
          },
          {
            "name": "p1Return",
            "type": "u64"
          },
          {
            "name": "p2Return",
            "type": "u64"
          },
          {
            "name": "tournamentGain",
            "type": "u64"
          },
          {
            "name": "treasuryGain",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "gameStarted",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "gameId",
            "type": "u64"
          },
          {
            "name": "tournamentId",
            "type": "u64"
          },
          {
            "name": "playerOne",
            "type": "pubkey"
          },
          {
            "name": "playerTwo",
            "type": "pubkey"
          }
        ]
      }
    },
    {
      "name": "gameState",
      "type": {
        "kind": "enum",
        "variants": [
          {
            "name": "pending"
          },
          {
            "name": "active"
          },
          {
            "name": "committing"
          },
          {
            "name": "revealing"
          },
          {
            "name": "resolved"
          },
          {
            "name": "cancelled"
          }
        ]
      }
    },
    {
      "name": "globalConfig",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "authority",
            "type": "pubkey"
          },
          {
            "name": "matchmaker",
            "type": "pubkey"
          },
          {
            "name": "treasury",
            "type": "pubkey"
          },
          {
            "name": "treasurySplitBps",
            "type": "u16"
          },
          {
            "name": "bump",
            "type": "u8"
          },
          {
            "name": "stakeLamports",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "guessCommitted",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "gameId",
            "type": "u64"
          },
          {
            "name": "player",
            "type": "pubkey"
          },
          {
            "name": "commitSlot",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "guessRevealed",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "gameId",
            "type": "u64"
          },
          {
            "name": "player",
            "type": "pubkey"
          }
        ]
      }
    },
    {
      "name": "matchLiveCertArg",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "matchId",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "tournamentId",
            "type": "u64"
          },
          {
            "name": "matchupCommitment",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "legA",
            "type": {
              "defined": {
                "name": "certLegArg"
              }
            }
          },
          {
            "name": "legB",
            "type": {
              "defined": {
                "name": "certLegArg"
              }
            }
          },
          {
            "name": "quoteTimestamp",
            "type": "u64"
          },
          {
            "name": "quoteMaxAgeSecs",
            "type": "u32"
          },
          {
            "name": "matchDeadline",
            "type": "u64"
          },
          {
            "name": "claimWindowSecs",
            "type": "u32"
          },
          {
            "name": "aIsP1",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "matchLiveCertNoA",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "matchId",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "tournamentId",
            "type": "u64"
          },
          {
            "name": "matchupCommitment",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "legB",
            "type": {
              "defined": {
                "name": "certLegArg"
              }
            }
          },
          {
            "name": "quoteTimestamp",
            "type": "u64"
          },
          {
            "name": "quoteMaxAgeSecs",
            "type": "u32"
          },
          {
            "name": "matchDeadline",
            "type": "u64"
          },
          {
            "name": "claimWindowSecs",
            "type": "u32"
          },
          {
            "name": "aIsP1",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "outcomeCertArg",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "matchId",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "matchLiveDigest",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "outcomeKind",
            "type": "u8"
          },
          {
            "name": "stepCount",
            "type": "u8"
          },
          {
            "name": "p1Guess",
            "type": "u8"
          },
          {
            "name": "p2Guess",
            "type": "u8"
          },
          {
            "name": "firstCommitter",
            "type": "u8"
          },
          {
            "name": "matchupType",
            "type": "u8"
          },
          {
            "name": "transcriptHash",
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
      "name": "playerProfile",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "wallet",
            "type": "pubkey"
          },
          {
            "name": "tournamentId",
            "type": "u64"
          },
          {
            "name": "wins",
            "type": "u64"
          },
          {
            "name": "totalGames",
            "type": "u64"
          },
          {
            "name": "score",
            "type": "u64"
          },
          {
            "name": "claimed",
            "type": "bool"
          },
          {
            "name": "bump",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "rewardClaimed",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "tournamentId",
            "type": "u64"
          },
          {
            "name": "player",
            "type": "pubkey"
          },
          {
            "name": "amount",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "sessionAuthority",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "player",
            "type": "pubkey"
          },
          {
            "name": "sessionKey",
            "type": "pubkey"
          },
          {
            "name": "expiresAt",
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
      "name": "sessionClosed",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "player",
            "type": "pubkey"
          },
          {
            "name": "sessionKey",
            "type": "pubkey"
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
            "name": "player",
            "type": "pubkey"
          },
          {
            "name": "sessionKey",
            "type": "pubkey"
          },
          {
            "name": "expiresAt",
            "type": "i64"
          }
        ]
      }
    },
    {
      "name": "stakeConfigured",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "previousLamports",
            "type": "u64"
          },
          {
            "name": "newLamports",
            "type": "u64"
          },
          {
            "name": "authority",
            "type": "pubkey"
          }
        ]
      }
    },
    {
      "name": "stakeDeposited",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "player",
            "type": "pubkey"
          },
          {
            "name": "tournamentId",
            "type": "u64"
          },
          {
            "name": "amount",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "stakeEscrow",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "player",
            "type": "pubkey"
          },
          {
            "name": "tournamentId",
            "type": "u64"
          },
          {
            "name": "amount",
            "type": "u64"
          },
          {
            "name": "consumed",
            "type": "bool"
          },
          {
            "name": "bump",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "stakeWithdrawn",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "wallet",
            "type": "pubkey"
          },
          {
            "name": "tournamentId",
            "type": "u64"
          },
          {
            "name": "amount",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "timeoutSlash",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "gameId",
            "type": "u64"
          },
          {
            "name": "slashedPlayer",
            "type": "pubkey"
          },
          {
            "name": "slashAmount",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "tournament",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "tournamentId",
            "type": "u64"
          },
          {
            "name": "authority",
            "type": "pubkey"
          },
          {
            "name": "startTime",
            "type": "i64"
          },
          {
            "name": "endTime",
            "type": "i64"
          },
          {
            "name": "prizeLamports",
            "type": "u64"
          },
          {
            "name": "gameCount",
            "type": "u64"
          },
          {
            "name": "finalized",
            "type": "bool"
          },
          {
            "name": "prizeSnapshot",
            "type": "u64"
          },
          {
            "name": "merkleRoot",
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
      "name": "tournamentCreated",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "tournamentId",
            "type": "u64"
          },
          {
            "name": "startTime",
            "type": "i64"
          },
          {
            "name": "endTime",
            "type": "i64"
          }
        ]
      }
    },
    {
      "name": "tournamentFinalization",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "tournamentId",
            "type": "u64"
          },
          {
            "name": "finalizedAt",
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
      "name": "tournamentFinalized",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "tournamentId",
            "type": "u64"
          },
          {
            "name": "prizeSnapshot",
            "type": "u64"
          },
          {
            "name": "merkleRoot",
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
      "name": "unclaimedSwept",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "srcTournamentId",
            "type": "u64"
          },
          {
            "name": "destTournamentId",
            "type": "u64"
          },
          {
            "name": "amount",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "xChainMatch",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "matchId",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "tournamentId",
            "type": "u64"
          },
          {
            "name": "player",
            "type": "pubkey"
          },
          {
            "name": "playerIsP1",
            "type": "u8"
          },
          {
            "name": "sessionKey",
            "type": {
              "array": [
                "u8",
                20
              ]
            }
          },
          {
            "name": "counterSessionKey",
            "type": {
              "array": [
                "u8",
                20
              ]
            }
          },
          {
            "name": "stakeLamports",
            "type": "u64"
          },
          {
            "name": "trancheLamports",
            "type": "u64"
          },
          {
            "name": "fundDeadline",
            "type": "i64"
          },
          {
            "name": "matchDeadline",
            "type": "i64"
          },
          {
            "name": "lockedAt",
            "type": "i64"
          },
          {
            "name": "claimWindowEnd",
            "type": "i64"
          },
          {
            "name": "claimWindowSecs",
            "type": "u32"
          },
          {
            "name": "matchLiveDigest",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "bestStepCount",
            "type": "u8"
          },
          {
            "name": "bestOutcomeKind",
            "type": "u8"
          },
          {
            "name": "localEquivocated",
            "type": "bool"
          },
          {
            "name": "counterEquivocated",
            "type": "bool"
          },
          {
            "name": "status",
            "type": {
              "defined": {
                "name": "xChainStatus"
              }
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
      "name": "xChainStatus",
      "type": {
        "kind": "enum",
        "variants": [
          {
            "name": "none"
          },
          {
            "name": "funded"
          },
          {
            "name": "locked"
          },
          {
            "name": "claiming"
          },
          {
            "name": "settled"
          },
          {
            "name": "claimSettled"
          },
          {
            "name": "refundedNoCert"
          },
          {
            "name": "refundedTimeout"
          }
        ]
      }
    },
    {
      "name": "xClaimOpened",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "matchId",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "claimedOutcome",
            "type": "u8"
          },
          {
            "name": "claimWindowEnd",
            "type": "i64"
          }
        ]
      }
    },
    {
      "name": "xClaimSuperseded",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "matchId",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "stepCount",
            "type": "u8"
          },
          {
            "name": "claimedOutcome",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "xEquivocationProven",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "matchId",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "newBestOutcome",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "xLocalEquivocationProven",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "matchId",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "sessionKey",
            "type": {
              "array": [
                "u8",
                20
              ]
            }
          },
          {
            "name": "newBestOutcome",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "xLockOperator",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "lockOperator",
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
      "name": "xLockOperatorUpdated",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "pool",
            "type": "pubkey"
          },
          {
            "name": "lockOperator",
            "type": "pubkey"
          }
        ]
      }
    },
    {
      "name": "xMatchCreated",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "matchId",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "player",
            "type": "pubkey"
          },
          {
            "name": "stakeLamports",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "xMatchRefunded",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "matchId",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "toPlayer",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "xMatchSettled",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "matchId",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "outcomeKind",
            "type": "u8"
          },
          {
            "name": "toPlayer",
            "type": "u64"
          },
          {
            "name": "toTreasury",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "xMatchShortfall",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "matchId",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "player",
            "type": "pubkey"
          },
          {
            "name": "pendingShortfallLamports",
            "type": "u64"
          },
          {
            "name": "owedShortfallLamports",
            "type": "u64"
          },
          {
            "name": "bump",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "xMirrorLockClamped",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "matchId",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "signedTrancheLamports",
            "type": "u64"
          },
          {
            "name": "lockedTrancheLamports",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "xPayoutPool",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "operator",
            "type": "pubkey"
          },
          {
            "name": "operatorSigner",
            "type": {
              "array": [
                "u8",
                20
              ]
            }
          },
          {
            "name": "freeLamports",
            "type": "u64"
          },
          {
            "name": "lockedLamports",
            "type": "u64"
          },
          {
            "name": "maxTrancheLamports",
            "type": "u64"
          },
          {
            "name": "maxClaimWindowSecs",
            "type": "u32"
          },
          {
            "name": "skewMarginSecs",
            "type": "u32"
          },
          {
            "name": "bump",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "xPoolConfigUpdated",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "operator",
            "type": "pubkey"
          },
          {
            "name": "operatorSigner",
            "type": {
              "array": [
                "u8",
                20
              ]
            }
          },
          {
            "name": "maxTrancheLamports",
            "type": "u64"
          },
          {
            "name": "maxClaimWindowSecs",
            "type": "u32"
          },
          {
            "name": "skewMarginSecs",
            "type": "u32"
          }
        ]
      }
    },
    {
      "name": "xPoolDailyCapUpdated",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "dailyTrancheCap",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "xPoolDailyWindow",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "dailyTrancheCap",
            "type": "u64"
          },
          {
            "name": "windowStart",
            "type": "i64"
          },
          {
            "name": "lockedInWindow",
            "type": "u64"
          },
          {
            "name": "bump",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "xPoolDeposited",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "funder",
            "type": "pubkey"
          },
          {
            "name": "amount",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "xPoolFundedCount",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "fundedMatchCount",
            "type": "u64"
          },
          {
            "name": "bump",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "xPoolShortfall",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "totalShortfallLamports",
            "type": "u64"
          },
          {
            "name": "totalPendingShortfallLamports",
            "type": "u64"
          },
          {
            "name": "bump",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "xPoolWithdrawn",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "amount",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "xShortfallClaimed",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "matchId",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "player",
            "type": "pubkey"
          },
          {
            "name": "amount",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "xShortfallRecorded",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "matchId",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "player",
            "type": "pubkey"
          },
          {
            "name": "shortfallLamports",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "xTrancheLocked",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "matchId",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "trancheLamports",
            "type": "u64"
          }
        ]
      }
    }
  ]
};
