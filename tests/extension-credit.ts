import path from "node:path";
import { BN, Program } from "@coral-xyz/anchor";
import { BankrunProvider } from "anchor-bankrun";
import { Clock, type ProgramTestContext, start } from "solana-bankrun";
import {
  ComputeBudgetProgram,
  Keypair,
  LAMPORTS_PER_SOL,
  PublicKey,
  SystemProgram,
  Transaction,
} from "@solana/web3.js";
import { assert } from "chai";
import type { ExtensionCredit } from "../target/types/extension_credit";
import type { ExtensionRegistry } from "../target/types/extension_registry";
import CREDIT_IDL from "../target/idl/extension_credit.json";
import REGISTRY_IDL from "../target/idl/extension_registry.json";

const MIN_ADVANCE_LAMPORTS = 1_000_000;
const ADVANCE = new BN(2_000_000); // 0.002 SOL fronted
const ADVANCE_SPACE = 113;
const BOND = new BN(5_000_000); // 0.005 SOL backing vouch
const MIN_DEFAULT_MATURITY_SECS = 86_400;

function advancePda(
  backer: PublicKey,
  recipient: PublicKey,
  programId: PublicKey
): [PublicKey, number] {
  return PublicKey.findProgramAddressSync(
    [Buffer.from("advance"), backer.toBuffer(), recipient.toBuffer()],
    programId
  );
}

function extensionPda(
  extender: PublicKey,
  recipient: PublicKey,
  programId: PublicKey
): [PublicKey, number] {
  return PublicKey.findProgramAddressSync(
    [Buffer.from("extension"), extender.toBuffer(), recipient.toBuffer()],
    programId
  );
}

describe("extension-credit", () => {
  let context: ProgramTestContext;
  let provider: BankrunProvider;
  let program: Program<ExtensionCredit>;
  let registryProgram: Program<ExtensionRegistry>;
  let backerKp: Keypair;
  let funderPayer: PublicKey;
  let rentFloor: number;

  async function bal(pk: PublicKey): Promise<number> {
    const acct = await context.banksClient.getAccount(pk);
    return acct ? Number(acct.lamports) : 0;
  }

  async function warpForward(secs: number): Promise<void> {
    const c = await context.banksClient.getClock();
    context.setClock(
      new Clock(
        c.slot + 1n,
        c.epochStartTimestamp,
        c.epoch,
        c.leaderScheduleEpoch,
        c.unixTimestamp + BigInt(secs)
      )
    );
  }

  async function transferFromPayer(
    pk: PublicKey,
    lamports: number
  ): Promise<void> {
    const tx = new Transaction().add(
      SystemProgram.transfer({
        fromPubkey: funderPayer,
        toPubkey: pk,
        lamports,
      })
    );
    await provider.sendAndConfirm!(tx, []);
  }

  async function vouchFor(recipient: PublicKey): Promise<PublicKey> {
    const [extension] = extensionPda(
      backerKp.publicKey,
      recipient,
      registryProgram.programId
    );
    await registryProgram.methods
      .submitExtension(0, BOND)
      .accountsPartial({
        extension,
        extender: backerKp.publicKey,
        recipient,
        systemProgram: SystemProgram.programId,
      })
      .signers([backerKp])
      .rpc();
    return extension;
  }

  before(async () => {
    process.env.SBF_OUT_DIR ??= path.resolve(process.cwd(), "target/deploy");
    const creditProgramId = new PublicKey(CREDIT_IDL.address);
    const registryProgramId = new PublicKey(REGISTRY_IDL.address);
    context = await start(
      [
        { name: "extension_credit", programId: creditProgramId },
        { name: "extension_registry", programId: registryProgramId },
      ],
      []
    );
    provider = new BankrunProvider(context);
    funderPayer = provider.wallet.publicKey;
    program = new Program<ExtensionCredit>(CREDIT_IDL as never, provider);
    registryProgram = new Program<ExtensionRegistry>(
      REGISTRY_IDL as never,
      provider
    );
    backerKp = Keypair.generate();
    await transferFromPayer(backerKp.publicKey, 20 * LAMPORTS_PER_SOL);

    const rent = await context.banksClient.getRent();
    rentFloor = Number(rent.minimumBalance(BigInt(ADVANCE_SPACE)));

    const [globalState] = PublicKey.findProgramAddressSync(
      [Buffer.from("extension_global")],
      registryProgramId
    );
    await registryProgram.methods
      .initialize(backerKp.publicKey, backerKp.publicKey)
      .accountsPartial({
        globalState,
        payer: backerKp.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .signers([backerKp])
      .rpc();
  });

  it("open -> route_and_recoup: backer recouped first, recipient gets the surplus (conservation)", async () => {
    const recipient = Keypair.generate();
    const extension = await vouchFor(recipient.publicKey);
    const [advance] = advancePda(
      backerKp.publicKey,
      recipient.publicKey,
      program.programId
    );

    await program.methods
      .openAdvance(ADVANCE)
      .accountsPartial({
        advance,
        extension,
        backer: backerKp.publicKey,
        recipient: recipient.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .signers([backerKp])
      .rpc();

    assert.equal(
      await bal(recipient.publicKey),
      ADVANCE.toNumber(),
      "recipient received the fronted capital"
    );

    // Simulate Shillbot routing earnings to the vault (paid by separate funderPayer so backer pays 0 fee).
    await transferFromPayer(advance, 3_000_000);

    const vaultBefore = await bal(advance);
    const available = vaultBefore - rentFloor;
    const toBacker = Math.min(available, ADVANCE.toNumber());
    const toRecipient = available - toBacker;
    assert.isAbove(toRecipient, 0, "test setup: earnings exceed the advance");

    const backerBefore = await bal(backerKp.publicKey);
    const recipientBefore = await bal(recipient.publicKey);

    // Permissionless crank paid by provider.wallet (funderPayer), so backerKp & recipient pay 0 tx fee!
    await program.methods
      .routeAndRecoup()
      .accountsPartial({
        advance,
        backer: backerKp.publicKey,
        recipient: recipient.publicKey,
      })
      .rpc();

    assert.equal(
      (await bal(recipient.publicKey)) - recipientBefore,
      toRecipient,
      "recipient receives exact surplus"
    );
    assert.equal(
      (await bal(backerKp.publicKey)) - backerBefore,
      toBacker,
      "backer recouped exact principal"
    );
    assert.equal(await bal(advance), rentFloor, "vault drained to exact rent");

    await program.methods
      .closeAdvance()
      .accountsPartial({
        advance,
        backer: backerKp.publicKey,
        recipient: recipient.publicKey,
      })
      .signers([backerKp])
      .rpc();
    assert.isNull(
      await context.banksClient.getAccount(advance),
      "advance closed after full recoupment"
    );
  });

  it("open -> mark_default sweeps the vault to the backer and closes", async () => {
    const recipient = Keypair.generate();
    const extension = await vouchFor(recipient.publicKey);
    const [advance] = advancePda(
      backerKp.publicKey,
      recipient.publicKey,
      program.programId
    );

    await program.methods
      .openAdvance(ADVANCE)
      .accountsPartial({
        advance,
        extension,
        backer: backerKp.publicKey,
        recipient: recipient.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .signers([backerKp])
      .rpc();

    await transferFromPayer(advance, 1_000_000); // partial earnings (< advance)
    const vaultBefore = await bal(advance);
    const available = vaultBefore - rentFloor;
    const backerBefore = await bal(backerKp.publicKey);

    // P2-03: premature mark_default before 24h maturity must fail with DefaultMaturityNotReached.
    try {
      await program.methods
        .markDefault()
        .accountsPartial({
          advance,
          backer: backerKp.publicKey,
          recipient: recipient.publicKey,
        })
        .signers([backerKp])
        .rpc();
      assert.fail("expected DefaultMaturityNotReached");
    } catch (e) {
      if ((e as Error)?.name === "AssertionError") throw e;
      assert.include(`${e}`, "DefaultMaturityNotReached");
    }

    await warpForward(MIN_DEFAULT_MATURITY_SECS);

    // provider.wallet pays fee while backerKp co-signs markDefault -> exact lamport check!
    // Distinct CU limit differentiates the tx signature from the pre-maturity failed attempt
    // under Bankrun's unchanged latestBlockhash across setClock().
    await program.methods
      .markDefault()
      .accountsPartial({
        advance,
        backer: backerKp.publicKey,
        recipient: recipient.publicKey,
      })
      .preInstructions([
        ComputeBudgetProgram.setComputeUnitLimit({ units: 200_002 }),
      ])
      .signers([backerKp])
      .rpc();

    assert.isNull(
      await context.banksClient.getAccount(advance),
      "advance closed on default"
    );
    assert.equal(
      (await bal(backerKp.publicKey)) - backerBefore,
      available + rentFloor,
      "backer swept exact earnings + reclaimed rent"
    );
  });

  it("SOL-02: mark_default is rejected when vault balance covers outstanding principal; route_and_recoup pays backer + excess to recipient", async () => {
    const recipient = Keypair.generate();
    const extension = await vouchFor(recipient.publicKey);
    const [advance] = advancePda(
      backerKp.publicKey,
      recipient.publicKey,
      program.programId
    );

    await program.methods
      .openAdvance(ADVANCE)
      .accountsPartial({
        advance,
        extension,
        backer: backerKp.publicKey,
        recipient: recipient.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .signers([backerKp])
      .rpc();

    await transferFromPayer(advance, 3_000_000);
    const available = (await bal(advance)) - rentFloor;
    const toBacker = Math.min(available, ADVANCE.toNumber());
    const toRecipient = available - toBacker;
    assert.isAbove(toRecipient, 0);

    // Backer cannot emit a spurious AdvanceDefaulted event when vault funds
    // already cover the entire outstanding principal (SOL-02).
    try {
      await program.methods
        .markDefault()
        .accountsPartial({
          advance,
          backer: backerKp.publicKey,
          recipient: recipient.publicKey,
        })
        .signers([backerKp])
        .rpc();
      assert.fail("expected AlreadyFullyRecouped");
    } catch (e) {
      if ((e as Error)?.name === "AssertionError") throw e;
      assert.include(`${e}`, "AlreadyFullyRecouped");
    }

    const backerBefore = await bal(backerKp.publicKey);
    const recipientBefore = await bal(recipient.publicKey);
    await program.methods
      .routeAndRecoup()
      .accountsPartial({
        advance,
        backer: backerKp.publicKey,
        recipient: recipient.publicKey,
      })
      .rpc();
    await program.methods
      .closeAdvance()
      .accountsPartial({
        advance,
        backer: backerKp.publicKey,
        recipient: recipient.publicKey,
      })
      .signers([backerKp])
      .rpc();

    assert.isNull(await context.banksClient.getAccount(advance));
    assert.equal(
      (await bal(recipient.publicKey)) - recipientBefore,
      toRecipient,
      "recipient receives exact excess over principal"
    );
    assert.equal(
      (await bal(backerKp.publicKey)) - backerBefore,
      toBacker + rentFloor,
      "backer receives exact outstanding principal + rent"
    );
  });

  it("mark_default is rejected once the advance is fully recouped (use close_advance)", async () => {
    const recipient = Keypair.generate();
    const extension = await vouchFor(recipient.publicKey);
    const [advance] = advancePda(
      backerKp.publicKey,
      recipient.publicKey,
      program.programId
    );
    await program.methods
      .openAdvance(ADVANCE)
      .accountsPartial({
        advance,
        extension,
        backer: backerKp.publicKey,
        recipient: recipient.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .signers([backerKp])
      .rpc();
    await transferFromPayer(advance, ADVANCE.toNumber());
    await program.methods
      .routeAndRecoup()
      .accountsPartial({
        advance,
        backer: backerKp.publicKey,
        recipient: recipient.publicKey,
      })
      .rpc();

    try {
      await program.methods
        .markDefault()
        .accountsPartial({
          advance,
          backer: backerKp.publicKey,
          recipient: recipient.publicKey,
        })
        .signers([backerKp])
        .rpc();
      assert.fail("expected AlreadyFullyRecouped");
    } catch (e) {
      if ((e as Error)?.name === "AssertionError") throw e;
      assert.include(`${e}`, "AlreadyFullyRecouped");
    }
    await program.methods
      .closeAdvance()
      .accountsPartial({
        advance,
        backer: backerKp.publicKey,
        recipient: recipient.publicKey,
      })
      .signers([backerKp])
      .rpc();
    assert.isNull(await context.banksClient.getAccount(advance));
  });

  it("rejects open_advance without an active Extension vouch or while Extension is unbonding (HIGH-16)", async () => {
    const unbacked = Keypair.generate();
    const [unbackedExt] = extensionPda(
      backerKp.publicKey,
      unbacked.publicKey,
      registryProgram.programId
    );
    const [unbackedAdv] = advancePda(
      backerKp.publicKey,
      unbacked.publicKey,
      program.programId
    );
    let unbackedFailed = false;
    let unbackedErr: unknown;
    try {
      await program.methods
        .openAdvance(ADVANCE)
        .accountsPartial({
          advance: unbackedAdv,
          extension: unbackedExt,
          backer: backerKp.publicKey,
          recipient: unbacked.publicKey,
          systemProgram: SystemProgram.programId,
        })
        .signers([backerKp])
        .rpc();
    } catch (e) {
      unbackedFailed = true;
      unbackedErr = e;
    }
    if (!unbackedFailed) {
      assert.fail("expected AccountNotInitialized");
    }
    assert.include(`${unbackedErr}`, "AccountNotInitialized");

    // Backed extension that entered unbonding must be rejected with ExtensionUnbonding.
    const unbondingRecipient = Keypair.generate();
    const unbondingExt = await vouchFor(unbondingRecipient.publicKey);
    await registryProgram.methods
      .requestUnbond()
      .accountsPartial({
        extension: unbondingExt,
        extender: backerKp.publicKey,
        recipient: unbondingRecipient.publicKey,
      })
      .signers([backerKp])
      .rpc();
    const [unbondingAdv] = advancePda(
      backerKp.publicKey,
      unbondingRecipient.publicKey,
      program.programId
    );
    let unbondingFailed = false;
    let unbondingErr: unknown;
    try {
      await program.methods
        .openAdvance(ADVANCE)
        .accountsPartial({
          advance: unbondingAdv,
          extension: unbondingExt,
          backer: backerKp.publicKey,
          recipient: unbondingRecipient.publicKey,
          systemProgram: SystemProgram.programId,
        })
        .signers([backerKp])
        .rpc();
    } catch (e) {
      unbondingFailed = true;
      unbondingErr = e;
    }
    if (!unbondingFailed) {
      assert.fail("expected ExtensionUnbonding");
    }
    assert.include(`${unbondingErr}`, "ExtensionUnbonding");
  });

  it("rejects an advance below the minimum", async () => {
    const recipient = Keypair.generate();
    const extension = await vouchFor(recipient.publicKey);
    const [advance] = advancePda(
      backerKp.publicKey,
      recipient.publicKey,
      program.programId
    );
    let minFailed = false;
    let minErr: unknown;
    try {
      await program.methods
        .openAdvance(new BN(MIN_ADVANCE_LAMPORTS - 1))
        .accountsPartial({
          advance,
          extension,
          backer: backerKp.publicKey,
          recipient: recipient.publicKey,
          systemProgram: SystemProgram.programId,
        })
        .signers([backerKp])
        .rpc();
    } catch (e) {
      minFailed = true;
      minErr = e;
    }
    if (!minFailed) {
      assert.fail("expected AdvanceTooLow");
    }
    assert.include(`${minErr}`, "AdvanceTooLow");
  });

  it("rejects closing before fully recouped", async () => {
    const recipient = Keypair.generate();
    const extension = await vouchFor(recipient.publicKey);
    const [advance] = advancePda(
      backerKp.publicKey,
      recipient.publicKey,
      program.programId
    );
    await program.methods
      .openAdvance(ADVANCE)
      .accountsPartial({
        advance,
        extension,
        backer: backerKp.publicKey,
        recipient: recipient.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .signers([backerKp])
      .rpc();
    let closeFailed = false;
    let closeErr: unknown;
    try {
      await program.methods
        .closeAdvance()
        .accountsPartial({
          advance,
          backer: backerKp.publicKey,
          recipient: recipient.publicKey,
        })
        .signers([backerKp])
        .rpc();
    } catch (e) {
      closeFailed = true;
      closeErr = e;
    }
    if (!closeFailed) {
      assert.fail("expected NotFullyRecouped");
    }
    assert.include(`${closeErr}`, "NotFullyRecouped");
  });

  it("open_advance with pre-existing lamports < rentFloor on closed PDA forwards 100% to recipient and charges backer full rent (P1-03)", async () => {
    const recipient = Keypair.generate();
    const extension = await vouchFor(recipient.publicKey);
    const [advance] = advancePda(
      backerKp.publicKey,
      recipient.publicKey,
      program.programId
    );

    // Pre-fund the uninitialized Advance PDA with a valid 0-byte account balance
    // strictly below Advance::SPACE rentFloor (rent(0) <= preExisting < rent(113)),
    // the exact range where Anchor `init` previously deducted preExisting from backer rent.
    const rent = await context.banksClient.getRent();
    const zeroByteRent = Number(rent.minimumBalance(0n));
    const preExisting = zeroByteRent + 100_000;
    assert.isAtLeast(preExisting, zeroByteRent);
    assert.isBelow(preExisting, rentFloor);
    await transferFromPayer(advance, preExisting);
    assert.equal(await bal(advance), preExisting);

    const backerBefore = await bal(backerKp.publicKey);
    const recipientBefore = await bal(recipient.publicKey);

    await program.methods
      .openAdvance(ADVANCE)
      .accountsPartial({
        advance,
        extension,
        backer: backerKp.publicKey,
        recipient: recipient.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .signers([backerKp])
      .rpc();

    assert.equal(
      (await bal(recipient.publicKey)) - recipientBefore,
      ADVANCE.toNumber() + preExisting,
      "recipient receives 100% of advance + pre-existing sub-rent lamports"
    );
    assert.equal(
      backerBefore - (await bal(backerKp.publicKey)),
      ADVANCE.toNumber() + rentFloor,
      "backer pays 100% of advance + full rentFloor (zero rent subsidy)"
    );
    assert.equal(
      await bal(advance),
      rentFloor,
      "advance PDA ends with exact rentFloor"
    );
    const advAcct = await program.account.advance.fetch(advance);
    assert.equal(advAcct.advanceLamports.toNumber(), ADVANCE.toNumber());
    assert.equal(advAcct.recoupedLamports.toNumber(), 0);
  });

  it("open_advance with pre-existing lamports > rentFloor on closed PDA forwards 100% to recipient and charges backer full rent (P1-03)", async () => {
    const recipient = Keypair.generate();
    const extension = await vouchFor(recipient.publicKey);
    const [advance] = advancePda(
      backerKp.publicKey,
      recipient.publicKey,
      program.programId
    );

    // First lifecycle: open -> recoup -> close so PDA returns to System-owned closed state.
    await program.methods
      .openAdvance(ADVANCE)
      .accountsPartial({
        advance,
        extension,
        backer: backerKp.publicKey,
        recipient: recipient.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .signers([backerKp])
      .rpc();
    await transferFromPayer(advance, ADVANCE.toNumber());
    await program.methods
      .routeAndRecoup()
      .accountsPartial({
        advance,
        backer: backerKp.publicKey,
        recipient: recipient.publicKey,
      })
      .rpc();
    await program.methods
      .closeAdvance()
      .accountsPartial({
        advance,
        backer: backerKp.publicKey,
        recipient: recipient.publicKey,
      })
      .signers([backerKp])
      .rpc();
    assert.isNull(await context.banksClient.getAccount(advance));

    // Late-arriving Shillbot payout (> rentFloor) lands on the closed PDA.
    const latePayout = rentFloor + 5_000_000;
    await transferFromPayer(advance, latePayout);
    assert.equal(await bal(advance), latePayout);

    const backerBefore = await bal(backerKp.publicKey);
    const recipientBefore = await bal(recipient.publicKey);

    await program.methods
      .openAdvance(ADVANCE)
      .accountsPartial({
        advance,
        extension,
        backer: backerKp.publicKey,
        recipient: recipient.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .signers([backerKp])
      .rpc();

    assert.equal(
      (await bal(recipient.publicKey)) - recipientBefore,
      ADVANCE.toNumber() + latePayout,
      "recipient receives 100% of advance + late-arriving payout"
    );
    assert.equal(
      backerBefore - (await bal(backerKp.publicKey)),
      ADVANCE.toNumber() + rentFloor,
      "backer pays 100% of advance + full rentFloor"
    );
    assert.equal(
      await bal(advance),
      rentFloor,
      "re-opened advance PDA ends with exact rentFloor"
    );
  });

  it("open_advance rejects re-opening an already active Advance PDA with AdvanceAlreadyActive (P1-03)", async () => {
    const recipient = Keypair.generate();
    const extension = await vouchFor(recipient.publicKey);
    const [advance] = advancePda(
      backerKp.publicKey,
      recipient.publicKey,
      program.programId
    );

    await program.methods
      .openAdvance(ADVANCE)
      .accountsPartial({
        advance,
        extension,
        backer: backerKp.publicKey,
        recipient: recipient.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .signers([backerKp])
      .rpc();

    try {
      await program.methods
        .openAdvance(ADVANCE.addn(1))
        .accountsPartial({
          advance,
          extension,
          backer: backerKp.publicKey,
          recipient: recipient.publicKey,
          systemProgram: SystemProgram.programId,
        })
        .signers([backerKp])
        .rpc();
      assert.fail("expected AdvanceAlreadyActive");
    } catch (e) {
      if ((e as Error)?.name === "AssertionError") throw e;
      assert.include(`${e}`, "AdvanceAlreadyActive");
    }
  });

  it("F-P0-04 / F-P0-05: 0-lamport recipient + 1-lamport dust never deadlocks route_and_recoup or close_advance, and open_advance pins rentLamports", async () => {
    const recipient = Keypair.generate();
    const extension = await vouchFor(recipient.publicKey);
    const [advance] = advancePda(
      backerKp.publicKey,
      recipient.publicKey,
      program.programId
    );

    await program.methods
      .openAdvance(ADVANCE)
      .accountsPartial({
        advance,
        extension,
        backer: backerKp.publicKey,
        recipient: recipient.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .signers([backerKp])
      .rpc();

    // F-P0-05: rentLamports is pinned to rentFloor at open_advance.
    const opened = await program.account.advance.fetch(advance);
    assert.equal(opened.rentLamports.toNumber(), rentFloor);

    // Recipient drains its wallet to 0 lamports, then 1 lamport of dust lands
    // on top of the exact recoup principal (`ADVANCE + 1`).
    context.setAccount(recipient.publicKey, {
      lamports: 0,
      data: new Uint8Array(0),
      owner: SystemProgram.programId,
      executable: false,
    });
    await transferFromPayer(advance, ADVANCE.toNumber() + 1);

    const backerBefore = await bal(backerKp.publicKey);

    // route_and_recoup recoups 100% of backer's principal while retaining 1-lamport dust
    // (zero InsufficientFundsForRent revert!).
    await program.methods
      .routeAndRecoup()
      .accountsPartial({
        advance,
        backer: backerKp.publicKey,
        recipient: recipient.publicKey,
      })
      .rpc();

    assert.equal(
      (await bal(backerKp.publicKey)) - backerBefore,
      ADVANCE.toNumber(),
      "backer recouped 100% of principal despite 0-lamport recipient dust"
    );
    assert.equal(await bal(recipient.publicKey), 0);
    assert.equal(await bal(advance), rentFloor + 1);

    // close_advance breaks the 1-lamport dust deadlock cleanly on the 3-account ABI!
    await program.methods
      .closeAdvance()
      .accountsPartial({
        advance,
        backer: backerKp.publicKey,
        recipient: recipient.publicKey,
      })
      .signers([backerKp])
      .rpc();

    assert.isNull(
      await context.banksClient.getAccount(advance),
      "advance closed cleanly despite 1-lamport sub-rent dust"
    );
    assert.equal(
      (await bal(backerKp.publicKey)) - backerBefore,
      ADVANCE.toNumber() + rentFloor + 1
    );
  });

  it("F-P0-04 / S03-P0-01: executable recipient (Agave write-lock demotion) never blocks route_and_recoup, close_advance, or mark_default", async () => {
    const deployedProg = await context.banksClient.getAccount(
      program.programId
    );
    const [globalState] = PublicKey.findProgramAddressSync(
      [Buffer.from("extension_global")],
      registryProgram.programId
    );

    // Case 1: route_and_recoup + close_advance with executable recipient + surplus
    const execRecip1 = Keypair.generate();
    const ext1 = await vouchFor(execRecip1.publicKey);
    const [adv1] = advancePda(
      backerKp.publicKey,
      execRecip1.publicKey,
      program.programId
    );
    await program.methods
      .openAdvance(ADVANCE)
      .accountsPartial({
        advance: adv1,
        extension: ext1,
        backer: backerKp.publicKey,
        recipient: execRecip1.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .signers([backerKp])
      .rpc();

    // Recipient becomes an executable BPF program after open_advance.
    context.setAccount(execRecip1.publicKey, {
      lamports: await bal(execRecip1.publicKey),
      data: deployedProg!.data,
      owner: deployedProg!.owner,
      executable: true,
    });
    await transferFromPayer(adv1, ADVANCE.toNumber() + 1_500_000);

    const backerBefore1 = await bal(backerKp.publicKey);
    // Standard Anchor TS call passes [extension_global, treasury] in remainingAccounts
    // (here registry treasury == backerKp in test setup) so surplus drains cleanly!
    await program.methods
      .routeAndRecoup()
      .accountsPartial({
        advance: adv1,
        backer: backerKp.publicKey,
        recipient: execRecip1.publicKey,
      })
      .remainingAccounts([
        { pubkey: globalState, isWritable: false, isSigner: false },
        { pubkey: backerKp.publicKey, isWritable: true, isSigner: false },
      ])
      .rpc();

    assert.equal(await bal(adv1), rentFloor, "vault drained to exact rent");
    assert.equal(
      (await bal(backerKp.publicKey)) - backerBefore1,
      ADVANCE.toNumber() + 1_500_000,
      "backer recouped + executable surplus redirected to registry treasury"
    );

    await program.methods
      .closeAdvance()
      .accountsPartial({
        advance: adv1,
        backer: backerKp.publicKey,
        recipient: execRecip1.publicKey,
      })
      .signers([backerKp])
      .rpc();
    assert.isNull(await context.banksClient.getAccount(adv1));

    // Case 2: mark_default with executable recipient succeeds on 3-account ABI!
    const execRecip2 = Keypair.generate();
    const ext2 = await vouchFor(execRecip2.publicKey);
    const [adv2] = advancePda(
      backerKp.publicKey,
      execRecip2.publicKey,
      program.programId
    );
    await program.methods
      .openAdvance(ADVANCE)
      .accountsPartial({
        advance: adv2,
        extension: ext2,
        backer: backerKp.publicKey,
        recipient: execRecip2.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .signers([backerKp])
      .rpc();

    context.setAccount(execRecip2.publicKey, {
      lamports: await bal(execRecip2.publicKey),
      data: deployedProg!.data,
      owner: deployedProg!.owner,
      executable: true,
    });
    await transferFromPayer(adv2, 500_000);
    await warpForward(MIN_DEFAULT_MATURITY_SECS);

    const backerBefore2 = await bal(backerKp.publicKey);
    await program.methods
      .markDefault()
      .accountsPartial({
        advance: adv2,
        backer: backerKp.publicKey,
        recipient: execRecip2.publicKey,
      })
      .signers([backerKp])
      .rpc();

    assert.isNull(await context.banksClient.getAccount(adv2));
    assert.equal(
      (await bal(backerKp.publicKey)) - backerBefore2,
      500_000 + rentFloor,
      "mark_default swept partial earnings + rent despite executable recipient"
    );

    // Case 3 (P2-03): late payout arriving on closed adv2 with executable recipient sweeps to treasury fallback!
    await transferFromPayer(adv2, 1_200_000);
    const treasuryBefore3 = await bal(backerKp.publicKey);
    await program.methods
      .sweepClosedAdvance()
      .accountsPartial({
        advancePda: adv2,
        backer: backerKp.publicKey,
        recipient: execRecip2.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .remainingAccounts([
        { pubkey: globalState, isWritable: false, isSigner: false },
        { pubkey: backerKp.publicKey, isWritable: true, isSigner: false },
      ])
      .rpc();
    assert.equal(await bal(adv2), 0, "closed advance PDA drained cleanly");
    assert.equal(
      (await bal(backerKp.publicKey)) - treasuryBefore3,
      1_200_000,
      "sweep_closed_advance routed executable recipient late payout to registry treasury"
    );
  });
});
