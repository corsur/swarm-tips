/**
 * Seed the LeanProof bounty catalog onto DEVNET as policy-4 (composable) campaigns.
 *
 * For every statement in tests/fixtures/lean/catalog/{open,solvable}/*.lean it
 * creates a `lean_policy: 4` LeanProof campaign (statement_lean = the exact file bytes)
 * and funds one task, so the board shows real standing bounties. Idempotent: a
 * campaign is tagged `brief.topic = "catalog:<name>"`; a re-run skips any tag
 * that already exists among the client's campaigns.
 *
 * Ladder rungs (`chain-*`) import versioned frozen chain definitions from
 * `SwarmProofs.Chains.*.Defs.V1` and declare `-- @depends-on: <prev-rung>` on Rung N+1.
 * Seeding refuses to post Rung N+1 until Rung N is promoted and `active` in
 * `proofs/SwarmProofs/registry.json`, refuses `lean_policy: 4` unless runner `/health`
 * reports `composable: true`, and gates every statement through both:
 *   1. Full-`import Mathlib` search probes (`exact?`, `solve_by_elim` + `apply?`,
 *      `hint`, `aesop` on positive, negated, and parent-implication statements) via
 *      `lake env lean` inside `proofs/SwarmProofs` with strict exhaustion parsing; and
 *   2. Live `shillbot-lean-runner` Stage A1 elaboration + fast tactic-blast probes.
 *
 * IMMUTABILITY AFTER POSTING: Editing `open/<stem>.lean` in place after a campaign has
 * been posted intentionally blocks registry promotion of in-flight tasks carrying the old
 * `statement_sha256` (`verify_catalog_statement_bytes` enforces exact byte-for-byte hash
 * parity against `open/<stem>.lean`). To revise a posted statement, move the old file to
 * `retired/` and create a new stem under `open/`.
 *
 * Supports `--network devnet` (default) and `--network mainnet` / `--mainnet`. Seeding
 * with REAL mainnet SOL is a founder decision — do NOT point this at mainnet without sign-off.
 */
import * as fs from "fs";
import * as os from "os";
import * as path from "path";
import * as crypto from "crypto";
import { execSync, spawnSync } from "child_process";
import { BN } from "@coral-xyz/anchor";
import {
  Connection,
  Keypair,
  LAMPORTS_PER_SOL,
  Transaction,
  VersionedTransaction,
} from "@solana/web3.js";
import {
  WalletTokenManager,
  fromSolanaKeypair,
  verifyBuiltTransaction,
} from "@swarm-tips/client";
import { loadKeypair } from "../e2e/devnet-harness";
import { assertClusterAndWalletGuard } from "../e2e/_guard";
import { LEAN_PROOF_PLATFORM } from "../../tests/harness/shillbot-steps";
import {
  LEAN_BOUNTY_POLICY_SIGNER_PUBKEY,
  SignedPolicyAttestation,
  verifySignedPolicyAttestation,
} from "./lean-policy-attestation";

export {
  LEAN_BOUNTY_POLICY_SIGNER_PUBKEY,
  SignedPolicyAttestation,
  verifySignedPolicyAttestation,
};

const API_BASE = process.env.SHILLBOT_API ?? "https://api.shillbot.org";
const ESCROW = new BN(2_000_000);
export const REPO_ROOT = path.join(__dirname, "..", "..");
export const CATALOG_DIR = path.join(
  REPO_ROOT,
  "tests",
  "fixtures",
  "lean",
  "catalog"
);
export const SWARM_PROOFS_ROOT = path.join(REPO_ROOT, "proofs", "SwarmProofs");
export const DEFAULT_REGISTRY_PATH = path.join(
  SWARM_PROOFS_ROOT,
  "registry.json"
);
export const DEFAULT_MAINNET_POLICY_PATH = path.join(
  CATALOG_DIR,
  "mainnet-policy.json"
);
export const DEFAULT_BOUNTY_SCOPE_PATH = path.join(
  REPO_ROOT,
  "policies",
  "bounty-scope.json"
);

export const ALLOWED_SWARM_LIBRARY_IMPORTS = new Set([
  "SwarmProofs.Chains.BSD.Defs.V1",
  "SwarmProofs.Chains.BSD.Defs.V2",
  "SwarmProofs.Chains.BoolFourier.Defs.V1",
  "SwarmProofs.Chains.BoolFourier.Defs.V2",
  "SwarmProofs.Chains.BoundedGaps.Defs.V1",
  "SwarmProofs.Chains.Circuits.Defs.V1",
  "SwarmProofs.Chains.Collatz.Defs.V1",
  "SwarmProofs.Chains.Condorcet.Defs.V1",
  "SwarmProofs.Chains.EFX.Defs.V1",
  "SwarmProofs.Chains.KRW.Defs.V1",
  "SwarmProofs.Chains.KochenSpecker.Defs.V1",
  "SwarmProofs.Chains.NavierStokes.Defs.V1",
  "SwarmProofs.Chains.PlanarJacobian.Defs.V1",
  "SwarmProofs.Chains.ProtocolMath.Defs.V1",
  "SwarmProofs.Chains.ProtocolMath.Defs.V2",
  "SwarmProofs.Chains.ProtocolMath.Defs.V3",
  "SwarmProofs.Chains.ProtocolMath.Defs.V4",
  "SwarmProofs.Chains.QuantumCircuits.Defs.V1",
  "SwarmProofs.Chains.QuantumInfo.Defs.V1",
  "SwarmProofs.Chains.RHAnalytic.Defs.V1",
  "SwarmProofs.Chains.RHLagarias.Defs.V1",
  "SwarmProofs.Chains.Smale.Defs.V1",
  "SwarmProofs.Chains.YangMills.Defs.V1",
  "SwarmProofs.Chains.Zauner.Defs.V1",
]);

export const UNFOLD_DEFS_BY_MODULE: Record<string, readonly string[]> = {
  "SwarmProofs.Chains.RHLagarias.Defs.V1": [
    "lagariasBound",
    "isSuperabundant",
    "isSquarefreePos",
    "lagariasEnvelopeRat",
    "expUpperRat",
    "logUpperRat",
    "sigmaDivisors",
    "sigmaNat",
    "sigmaRat",
    "harmonicNum",
    "harmonicRat",
  ],
  "SwarmProofs.Chains.RHAnalytic.Defs.V1": [
    "mertensSum",
    "mobiusInt",
    "primeFactorCount",
    "squarePrimeFactorCount",
  ],
  "SwarmProofs.Chains.BSD.Defs.V1": [
    "isCongruentNumber",
    "isCongruentTriangle",
  ],
  "SwarmProofs.Chains.Circuits.Defs.V1": [
    "evalCircuitFin",
    "evalCircuit",
    "isDeMorganOp",
  ],
  "SwarmProofs.Chains.BoolFourier.Defs.V1": [
    "boolSign",
    "chi",
    "boolExpect",
    "walshFourierCoeff",
    "flipBit",
    "coordInfluence",
    "totalInfluence",
    "boolVariance",
    "noiseOp",
    "noiseStability",
    "parityFin",
    "evalAC0",
    "ac0Depth",
    "ac0Size",
  ],
  "SwarmProofs.Chains.QuantumInfo.Defs.V1": [
    "matQuadForm",
    "IsHermitianPSD",
    "IsDensityMatrix",
    "IsQuantumObservable",
    "CommutingCHSHObservables",
    "chshOperator",
    "chshExpectation",
    "IsKrausChannel",
    "applyKraus",
    "xLogX",
    "vonNeumannEntropy",
    "OpNormSqLe",
    "IsProjectorFamily",
    "localProjectorHam",
    "IsFrustrationFree",
    "detectabilityProd",
    "SatisfiesKnillLaflamme",
    "HasSpectralGapGe",
  ],
  "SwarmProofs.Chains.NavierStokes.Defs.V1": [
    "DyadicNSParams.Valid",
    "dyadicRhs",
    "IsDyadicNSSolution",
    "dyadicEnergy",
    "dyadicDissipation",
    "dyadicSobolevSq",
    "boxModes",
    "IsRealField3D",
    "IsDivFree3D",
    "SupportedInBox",
    "vecDotConj",
    "advectScalar",
    "nsTrilinear3D",
    "modeNormSq",
    "galerkinEnergy3D",
    "galerkinEnstrophy3D",
  ],
  "SwarmProofs.Chains.ProtocolMath.Defs.V1": [
    "U64_MOD",
    "U128_MOD",
    "BPS_DENOMINATOR",
    "MAX_PROTOCOL_FEE_BPS",
    "u64CheckedAdd",
    "u64CheckedSub",
    "u64CheckedMul",
    "u64CheckedDiv",
    "u64SaturatingAdd",
    "u64SaturatingSub",
    "u64Min",
    "u128CheckedMul",
    "u128CheckedDiv",
    "u128ToU64",
    "mul_div_u64",
    "compute_route_and_recoup",
    "compute_mark_default",
    "compute_task_payout",
    "compute_xleg_split",
  ],
  "SwarmProofs.Chains.ProtocolMath.Defs.V2": [
    "ProtocolMathV2.BPS_DENOMINATOR",
    "ProtocolMathV2.MAX_PROTOCOL_FEE_BPS",
    "ProtocolMathV2.compute_task_payout_v2",
    "ProtocolMathV2.compute_xleg_split_v2",
  ],
  "SwarmProofs.Chains.ProtocolMath.Defs.V3": [
    "ProtocolMathV3.BPS_DENOMINATOR",
    "ProtocolMathV3.MAX_PROTOCOL_FEE_BPS",
    "ProtocolMathV3.compute_task_payout_v2",
    "ProtocolMathV3.compute_xleg_split_v2",
  ],
  "SwarmProofs.Chains.ProtocolMath.Defs.V4": [
    "ProtocolMathV4.BPS_DENOMINATOR",
    "ProtocolMathV4.MAX_PROTOCOL_FEE_BPS",
    "ProtocolMathV4.compute_task_payout_v2",
    "ProtocolMathV4.compute_xleg_split_v2",
  ],
  "SwarmProofs.Chains.BSD.Defs.V2": [
    "BSDThreePrimes567",
    "monskySelmerRank",
    "Monsky2PTheorem",
    "MonskyParityTheorem",
    "TwoDescentRankZero",
    "Omega2SelmerRank1Criterion",
    "SelmerRank1ImpliesCongruent",
    "BSDParityForCongruentCurves",
    "OpenBSDOmega2Selmer3",
    "OpenBSDOmega3SelmerGe3",
  ],
  "SwarmProofs.Chains.BoolFourier.Defs.V2": [
    "fourierEntropy",
    "maxFourierSq",
    "fourierMinEntropy",
    "IsWidthWDNF",
    "BoolFourierFEI",
    "BoolFourierConcentration",
    "BoolFourierFMEI",
    "BoolFourierMansour",
  ],
  "SwarmProofs.Chains.BoundedGaps.Defs.V1": [
    "PrimeGapLe",
    "IsAdmissibleTuple",
    "tupleDiam",
    "HasLevelOfDistribution",
    "MaynardVariationalBound",
    "MaynardTaoSieveEngine",
    "Admissible50Diam246",
    "PolymathM50EpsGt4",
  ],
  "SwarmProofs.Chains.Collatz.Defs.V1": [
    "collatzStep",
    "CollatzParent",
    "CollatzNoNontrivialCycles",
    "SyracuseParityNoSol",
    "TaoLogDensityAlmostBounded",
    "CollatzLogDensityOne",
    "ErdosStrausParent",
    "ErdosStrausMordell840",
    "LegendreParent",
    "ChebyshevSquareIntervalPos",
    "PrimeGapPow51",
    "LindstromSidonBound",
    "ChenGoldbachPPlusP2",
  ],
  "SwarmProofs.Chains.Condorcet.Defs.V1": [
    "IsCondorcetSet",
    "IsWeakCondorcetSet",
    "IsWeightedCondorcetSet",
    "IsMajHypergraphTransversal",
    "Condorcet4Parent",
    "Condorcet4Weighted",
    "Condorcet4HypergraphTransversal",
    "Condorcet4ProbabilisticCert",
    "Condorcet4Weak",
    "Condorcet4Odd",
    "CondorcetMinimaxAndFractional",
    "CondorcetELSLogAndSize5",
  ],
  "SwarmProofs.Chains.EFX.Defs.V1": [
    "IsEFX",
    "IsPartialEFX",
    "IsNonDegenerateVal",
    "IsEnvyCycleFree",
    "EFX4Parent",
    "EFX4NonDegenerate",
    "EFX4ExtendOneGood",
    "EnvyCycleElimination",
    "EFXIdoAndCharity",
  ],
  "SwarmProofs.Chains.KRW.Defs.V1": [
    "evalDMFormula",
    "dmDepth",
    "dmDepthOf",
    "kwDepth",
    "KWEquivalence",
    "ShannonFormulaDepthLB",
    "UnivIterCompCircuitUpper",
    "AffineDisperserB2LowerBound",
    "KRWAsymWeak",
    "KRWSelfWeak",
    "KRWExistInnerMux",
    "KRWUniversalOuter",
    "SizeN2NotInNC1",
  ],
  "SwarmProofs.Chains.KochenSpecker.Defs.V1": [
    "Is010Coloring",
    "IsKSSet3D",
    "NoKSSet3DLe",
    "IsMinimalEmbeddableKSGraph",
    "KS3D_MaxDegLe5",
    "KS3D_MaxDegGe6",
    "KS3D_GraphBound_18",
  ],
  "SwarmProofs.Chains.PlanarJacobian.Defs.V1": [
    "HasPolyInverse2",
    "PlanarJacobianFull",
    "DegreeDivisibilityJC",
    "JungVanDerKulk",
    "BBR2",
    "PlanarJacobianInjective",
    "PlanarJacobianOverQ",
    "LefschetzQToC",
    "AppelgateOnishiNagata",
  ],
  "SwarmProofs.Chains.QuantumCircuits.Defs.V1": [
    "IsBoundedDegreeLocal",
    "LowEnergyDepthLB",
    "NLTSLogDepthV2",
    "QPCPSuperLogDepthV2",
    "QPCPSqrtDepthV2",
    "ABN_LightConeConcentration",
    "ABN_FourierClusterUncertainty",
    "ABN_ExistsClusteredGoodCSS",
    "QLTCConstantSoundness",
    "StabilizerLogDepthBarrier",
    "NLStabV2",
  ],
  "SwarmProofs.Chains.Smale.Defs.V1": [
    "IsNormalizedPlanarCC6",
    "Smale6Parent",
    "IsComplexAKCC6",
    "NoComplexSingularSeqAK6",
    "BoundedComplexAffineVarietyIsFinite",
  ],
  "SwarmProofs.Chains.YangMills.Defs.V1": [
    "YMUniformGapAt",
    "YMUniformGap",
    "YMWeakCouplingGap",
    "YMBeta10Gap",
    "YMStrongCouplingGap",
    "YM_SC1_SingleLinkTV",
    "YM_SC2_DobrushinCovariance",
    "YM_SC3_PlaquetteGraphNeumann",
    "YM_SC4_PlaquetteBounds",
    "YMBlockDobrushin",
    "YMBlockDobrushinEngine",
    "YMTimeAxisGapAt",
    "YMTimeAxisEngine",
    "YMReflectionPositivity",
    "YMWilsonAreaLawAt",
    "YMWilsonAreaLaw",
    "YMStrongCouplingAreaLaw",
  ],
  "SwarmProofs.Chains.Zauner.Defs.V1": [
    "IsSicPovm",
    "ZaunerParent",
    "IsWHFiducial",
    "IsAFKOverlapMatrix",
    "ExistsWHFiducial",
    "ExistsAFKOverlapPhases",
  ],
};

/**
 * Wrapper definitions unfolded first via `dsimp only [...]` before `simp only [bridge_*]`
 * rewrites the underlying bridged arithmetic/divisor/harmonic/Möbius definitions.
 */
export const WRAPPER_DEFS_BY_MODULE: Record<string, readonly string[]> = {
  "SwarmProofs.Chains.RHLagarias.Defs.V1": [
    "lagariasBound",
    "isSuperabundant",
    "lagariasEnvelopeRat",
    "expUpperRat",
    "logUpperRat",
  ],
  "SwarmProofs.Chains.RHAnalytic.Defs.V1": ["squarePrimeFactorCount"],
  "SwarmProofs.Chains.BSD.Defs.V1": [
    "isCongruentNumber",
    "isCongruentTriangle",
  ],
  "SwarmProofs.Chains.Circuits.Defs.V1": [
    "evalCircuitFin",
    "evalCircuit",
    "isDeMorganOp",
  ],
  "SwarmProofs.Chains.BoolFourier.Defs.V1": [
    "boolVariance",
    "totalInfluence",
    "noiseStability",
  ],
  "SwarmProofs.Chains.QuantumInfo.Defs.V1": [
    "IsDensityMatrix",
    "CommutingCHSHObservables",
    "chshExpectation",
    "IsFrustrationFree",
    "HasSpectralGapGe",
  ],
  "SwarmProofs.Chains.NavierStokes.Defs.V1": [
    "DyadicNSParams.Valid",
    "IsDyadicNSSolution",
    "dyadicEnergy",
    "dyadicDissipation",
    "dyadicSobolevSq",
  ],
  "SwarmProofs.Chains.ProtocolMath.Defs.V1": [
    "BPS_DENOMINATOR",
    "MAX_PROTOCOL_FEE_BPS",
  ],
  "SwarmProofs.Chains.ProtocolMath.Defs.V2": [
    "ProtocolMathV2.BPS_DENOMINATOR",
    "ProtocolMathV2.MAX_PROTOCOL_FEE_BPS",
  ],
  "SwarmProofs.Chains.ProtocolMath.Defs.V3": [
    "ProtocolMathV3.BPS_DENOMINATOR",
    "ProtocolMathV3.MAX_PROTOCOL_FEE_BPS",
  ],
  "SwarmProofs.Chains.ProtocolMath.Defs.V4": [
    "ProtocolMathV4.BPS_DENOMINATOR",
    "ProtocolMathV4.MAX_PROTOCOL_FEE_BPS",
  ],
  "SwarmProofs.Chains.BSD.Defs.V2": [
    "Monsky2PTheorem",
    "MonskyParityTheorem",
    "TwoDescentRankZero",
    "Omega2SelmerRank1Criterion",
    "SelmerRank1ImpliesCongruent",
    "BSDParityForCongruentCurves",
    "OpenBSDOmega2Selmer3",
    "OpenBSDOmega3SelmerGe3",
  ],
  "SwarmProofs.Chains.BoolFourier.Defs.V2": [
    "BoolFourierFEI",
    "BoolFourierConcentration",
    "BoolFourierFMEI",
    "BoolFourierMansour",
  ],
  "SwarmProofs.Chains.BoundedGaps.Defs.V1": [
    "PrimeGapLe",
    "HasLevelOfDistribution",
    "MaynardTaoSieveEngine",
    "Admissible50Diam246",
    "PolymathM50EpsGt4",
  ],
  "SwarmProofs.Chains.Collatz.Defs.V1": [
    "CollatzParent",
    "SyracuseParityNoSol",
    "TaoLogDensityAlmostBounded",
    "CollatzLogDensityOne",
    "ErdosStrausMordell840",
    "ChebyshevSquareIntervalPos",
    "PrimeGapPow51",
    "LindstromSidonBound",
    "ChenGoldbachPPlusP2",
  ],
  "SwarmProofs.Chains.Condorcet.Defs.V1": [
    "Condorcet4Parent",
    "Condorcet4Weighted",
    "Condorcet4HypergraphTransversal",
    "Condorcet4ProbabilisticCert",
    "Condorcet4Weak",
    "Condorcet4Odd",
    "CondorcetMinimaxAndFractional",
    "CondorcetELSLogAndSize5",
  ],
  "SwarmProofs.Chains.EFX.Defs.V1": [
    "EFX4Parent",
    "EFX4NonDegenerate",
    "EFX4ExtendOneGood",
    "EnvyCycleElimination",
    "EFXIdoAndCharity",
  ],
  "SwarmProofs.Chains.KRW.Defs.V1": [
    "KWEquivalence",
    "ShannonFormulaDepthLB",
    "UnivIterCompCircuitUpper",
    "AffineDisperserB2LowerBound",
    "KRWAsymWeak",
    "KRWSelfWeak",
    "KRWExistInnerMux",
    "KRWUniversalOuter",
    "SizeN2NotInNC1",
  ],
  "SwarmProofs.Chains.KochenSpecker.Defs.V1": [
    "NoKSSet3DLe",
    "KS3D_MaxDegLe5",
    "KS3D_MaxDegGe6",
    "KS3D_GraphBound_18",
  ],
  "SwarmProofs.Chains.PlanarJacobian.Defs.V1": [
    "PlanarJacobianFull",
    "DegreeDivisibilityJC",
    "JungVanDerKulk",
    "BBR2",
    "PlanarJacobianInjective",
    "LefschetzQToC",
    "AppelgateOnishiNagata",
  ],
  "SwarmProofs.Chains.QuantumCircuits.Defs.V1": [
    "NLTSLogDepthV2",
    "QPCPSuperLogDepthV2",
    "QPCPSqrtDepthV2",
    "ABN_LightConeConcentration",
    "ABN_FourierClusterUncertainty",
    "ABN_ExistsClusteredGoodCSS",
    "QLTCConstantSoundness",
    "StabilizerLogDepthBarrier",
    "NLStabV2",
  ],
  "SwarmProofs.Chains.Smale.Defs.V1": [
    "Smale6Parent",
    "NoComplexSingularSeqAK6",
    "BoundedComplexAffineVarietyIsFinite",
  ],
  "SwarmProofs.Chains.YangMills.Defs.V1": [
    "YMUniformGap",
    "YMWeakCouplingGap",
    "YMBeta10Gap",
    "YMStrongCouplingGap",
    "YM_SC1_SingleLinkTV",
    "YM_SC2_DobrushinCovariance",
    "YM_SC3_PlaquetteGraphNeumann",
    "YM_SC4_PlaquetteBounds",
    "YMBlockDobrushin",
    "YMBlockDobrushinEngine",
    "YMTimeAxisGapAt",
    "YMTimeAxisEngine",
    "YMReflectionPositivity",
    "YMWilsonAreaLaw",
    "YMStrongCouplingAreaLaw",
  ],
  "SwarmProofs.Chains.Zauner.Defs.V1": [
    "ZaunerParent",
    "ExistsWHFiducial",
    "ExistsAFKOverlapPhases",
  ],
};

export const BRIDGE_LEMMAS_BY_DEFS_MODULE: Record<string, readonly string[]> = {
  "SwarmProofs.Chains.RHAnalytic.Defs.V1": [
    "bridge_primeFactorCount",
    "bridge_mobiusInt",
    "bridge_mertensSum",
    "bridge_primorial",
  ],
  "SwarmProofs.Chains.RHLagarias.Defs.V1": [
    "bridge_sigmaNat",
    "bridge_sigmaRat",
    "bridge_sigmaDivisors",
    "bridge_isSquarefreePos",
    "bridge_harmonicRat",
    "bridge_harmonicNum",
  ],
  "SwarmProofs.Chains.BSD.Defs.V1": [],
  "SwarmProofs.Chains.BSD.Defs.V2": [],
  "SwarmProofs.Chains.Circuits.Defs.V1": [],
  "SwarmProofs.Chains.BoolFourier.Defs.V1": [],
  "SwarmProofs.Chains.BoolFourier.Defs.V2": [],
  "SwarmProofs.Chains.BoundedGaps.Defs.V1": [],
  "SwarmProofs.Chains.Collatz.Defs.V1": [],
  "SwarmProofs.Chains.Condorcet.Defs.V1": [],
  "SwarmProofs.Chains.EFX.Defs.V1": [],
  "SwarmProofs.Chains.KRW.Defs.V1": [],
  "SwarmProofs.Chains.KochenSpecker.Defs.V1": [],
  "SwarmProofs.Chains.PlanarJacobian.Defs.V1": [],
  "SwarmProofs.Chains.QuantumCircuits.Defs.V1": [],
  "SwarmProofs.Chains.QuantumInfo.Defs.V1": [],
  "SwarmProofs.Chains.NavierStokes.Defs.V1": [],
  "SwarmProofs.Chains.ProtocolMath.Defs.V1": [],
  "SwarmProofs.Chains.ProtocolMath.Defs.V2": [],
  "SwarmProofs.Chains.ProtocolMath.Defs.V3": [],
  "SwarmProofs.Chains.ProtocolMath.Defs.V4": [],
  "SwarmProofs.Chains.Smale.Defs.V1": [],
  "SwarmProofs.Chains.YangMills.Defs.V1": [],
  "SwarmProofs.Chains.Zauner.Defs.V1": [],
};

export const FORBIDDEN_SHARED_WORD_TOKENS = [
  "axiom",
  "sorry",
  "sorryAx",
  "admit",
  "unsafe",
  "partial",
  "opaque",
  "meta",
  "constant",
  "extern",
  "implemented_by",
  "csimp",
  "macro",
  "macro_rules",
  "syntax",
  "elab",
  "elab_rules",
  "command_elab",
  "term_elab",
  "notation",
  "infix",
  "infixl",
  "infixr",
  "prefix",
  "postfix",
  "attribute",
  "deriving",
  "variable",
  "run_tac",
  "run_cmd",
  "run_elab",
  "by_elab",
  "native_decide",
  "ofReduceBool",
  "trustCompiler",
  "instance",
  "class",
  "initialize",
  "builtin_initialize",
  "unif_hint",
  "declare_syntax_cat",
  "simproc",
  "namespace",
  "section",
  "end",
  "local",
  "scoped",
  "dbg_trace",
  "throwError",
  "throwErrorAt",
  "throwNamedError",
  "throwNamedErrorAt",
  "logNamedError",
  "logNamedErrorAt",
  "logNamedWarning",
  "logNamedWarningAt",
] as const;

export const FORBIDDEN_COMPOSITION_SUBSTRINGS = [
  "@[",
  "#eval",
  "#check",
  "#print",
  "#reduce",
  "#synth",
  "Macro.trace",
  "println!",
] as const;

function isAsciiAlpha(ch: string): boolean {
  const v = ch.codePointAt(0) ?? -1;
  return (v >= 0x41 && v <= 0x5a) || (v >= 0x61 && v <= 0x7a);
}

function isAsciiDigit(ch: string): boolean {
  const v = ch.codePointAt(0) ?? -1;
  return v >= 0x30 && v <= 0x39;
}

function isAsciiHexDigit(ch: string): boolean {
  const v = ch.codePointAt(0) ?? -1;
  return (
    (v >= 0x30 && v <= 0x39) ||
    (v >= 0x41 && v <= 0x46) ||
    (v >= 0x61 && v <= 0x66)
  );
}

/** Exact Lean 4 `Init/Meta/Defs.lean` `isLetterLike`. */
function isLeanLetterLike(ch: string): boolean {
  const v = ch.codePointAt(0) ?? -1;
  return (
    (v >= 0x03b1 && v <= 0x03c9 && v !== 0x03bb) || // Lower Greek except `λ`
    (v >= 0x0391 && v <= 0x03a9 && v !== 0x03a0 && v !== 0x03a3) || // Upper Greek except `Π`, `Σ`
    (v >= 0x03ca && v <= 0x03fb) || // Coptic letters
    (v >= 0x1f00 && v <= 0x1ffe) || // Polytonic Greek Extended
    (v >= 0x2100 && v <= 0x214f) || // Letterlike Symbols
    (v >= 0x1d49c && v <= 0x1d59f) || // Mathematical Script / Double-struck / Fraktur
    (v >= 0x00c0 && v <= 0x00ff && v !== 0x00d7 && v !== 0x00f7) || // Latin-1 Supplement except `×`, `÷`
    (v >= 0x0100 && v <= 0x017f) // Latin Extended-A
  );
}

/** Exact Lean 4 `Init/Meta/Defs.lean` `isSubScriptAlnum` (excludes `'₊'`/`'₋'`). */
function isLeanSubscriptAlnum(ch: string): boolean {
  const v = ch.codePointAt(0) ?? -1;
  return (
    (v >= 0x2080 && v <= 0x2089) ||
    (v >= 0x2090 && v <= 0x209c) ||
    (v >= 0x1d62 && v <= 0x1d6a) ||
    v === 0x2c7c
  );
}

/** Unicode superscript characters that can take a trailing prime `'` in Lean/Mathlib notation (e.g. `f ⁻¹' s`, `f⁻¹' s`, `x²'`). */
function isLeanSuperscriptChar(ch: string): boolean {
  const v = ch.codePointAt(0) ?? -1;
  return (
    v === 0x00b2 || // ²
    v === 0x00b3 || // ³
    v === 0x00b9 || // ¹
    (v >= 0x2070 && v <= 0x207f) // ⁰, ⁱ, ⁴..⁹, ⁺, ⁻, ⁼, ⁽, ⁾, ⁿ
  );
}

function isLeanIdFirst(ch: string): boolean {
  return isAsciiAlpha(ch) || ch === "_" || isLeanLetterLike(ch);
}

function isLeanIdRest(ch: string): boolean {
  return (
    isLeanIdFirst(ch) ||
    isAsciiDigit(ch) ||
    ch === "'" ||
    ch === "!" ||
    ch === "?" ||
    isLeanSubscriptAlnum(ch)
  );
}

/** Scan a Lean 4 numeric literal matching Lean 4's `numberFnAux`. */
function scanLeanNumberLen(chars: string[], idx: number): number {
  const len = chars.length;
  if (idx >= len || !isAsciiDigit(chars[idx])) {
    return 0;
  }
  if (chars[idx] === "0" && idx + 1 < len) {
    const prefix = chars[idx + 1];
    if (prefix === "x" || prefix === "X") {
      let j = idx + 2;
      while (j < len && (isAsciiHexDigit(chars[j]) || chars[j] === "_")) {
        j++;
      }
      if (j > idx + 2) return j - idx;
    } else if (prefix === "b" || prefix === "B") {
      let j = idx + 2;
      while (
        j < len &&
        (chars[j] === "0" || chars[j] === "1" || chars[j] === "_")
      ) {
        j++;
      }
      if (j > idx + 2) return j - idx;
    } else if (prefix === "o" || prefix === "O") {
      let j = idx + 2;
      while (
        j < len &&
        ((chars[j] >= "0" && chars[j] <= "7") || chars[j] === "_")
      ) {
        j++;
      }
      if (j > idx + 2) return j - idx;
    }
  }
  let j = idx + 1;
  while (j < len && (isAsciiDigit(chars[j]) || chars[j] === "_")) {
    j++;
  }
  if (j < len && chars[j] === "." && chars[j + 1] !== ".") {
    if (j + 1 < len && isAsciiDigit(chars[j + 1])) {
      j++;
      while (j < len && (isAsciiDigit(chars[j]) || chars[j] === "_")) {
        j++;
      }
    } else if (chars[j + 1] === "e" || chars[j + 1] === "E") {
      let k = j + 2;
      if (chars[k] === "+" || chars[k] === "-") k++;
      if (k < len && isAsciiDigit(chars[k])) {
        k++;
        while (k < len && (isAsciiDigit(chars[k]) || chars[k] === "_")) {
          k++;
        }
        return k - idx;
      }
    }
  }
  if (chars[j] === "e" || chars[j] === "E") {
    let k = j + 1;
    if (chars[k] === "+" || chars[k] === "-") k++;
    if (k < len && isAsciiDigit(chars[k])) {
      k++;
      while (k < len && (isAsciiDigit(chars[k]) || chars[k] === "_")) {
        k++;
      }
      j = k;
    }
  }
  return j - idx;
}

function matchLeanCharLiteral(chars: string[], idx: number): number | null {
  if (idx + 2 < chars.length) {
    const c1 = chars[idx + 1];
    if (c1 !== "'" && c1 !== "\\" && chars[idx + 2] === "'") {
      return 3;
    }
  }
  if (idx + 3 < chars.length && chars[idx + 1] === "\\") {
    const esc = chars[idx + 2];
    if (esc !== "\n" && esc !== "\r" && chars[idx + 3] === "'") {
      return 4;
    }
    if (
      esc === "x" &&
      idx + 5 < chars.length &&
      /^[0-9a-fA-F]$/.test(chars[idx + 3]) &&
      /^[0-9a-fA-F]$/.test(chars[idx + 4]) &&
      chars[idx + 5] === "'"
    ) {
      return 6;
    }
    if (
      esc === "u" &&
      idx + 7 < chars.length &&
      [3, 4, 5, 6].every((k) => /^[0-9a-fA-F]$/.test(chars[idx + k])) &&
      chars[idx + 7] === "'"
    ) {
      return 8;
    }
  }
  return null;
}

const LEAN_INTERP_STRING_KEYWORDS = new Set([
  "dbg_trace",
  "throwError",
  "throwErrorAt",
  "throwNamedError",
  "throwNamedErrorAt",
  "logNamedError",
  "logNamedErrorAt",
  "logNamedWarning",
  "logNamedWarningAt",
]);

function isLeanInterpIdent(ident: string): boolean {
  return ident.endsWith("!") || LEAN_INTERP_STRING_KEYWORDS.has(ident);
}

type LeanTokenMode = "none" | "ident" | "number";

export function stripLeanComments(source: string): string {
  const chars = Array.from(source);
  let out = "";
  let blockDepth = 0;
  let mode: LeanTokenMode = "none";
  let numberEnd = 0;
  let prevWasIdentDot = false;
  let prevWasBacktick = false;
  let prevWasClosedGuillemet = false;
  let prevWasInterpPrefix = false;
  let identBuf = "";
  let identOverflowed = false;
  let identLastWasBang = false;

  const currentIdentIsInterp = (): boolean =>
    mode === "ident" &&
    (identLastWasBang ||
      (!identOverflowed && LEAN_INTERP_STRING_KEYWORDS.has(identBuf)));

  const isInterpPrefix = (): boolean =>
    prevWasInterpPrefix || currentIdentIsInterp();

  const clearTokenState = (): void => {
    mode = "none";
    numberEnd = 0;
    prevWasIdentDot = false;
    prevWasBacktick = false;
    prevWasClosedGuillemet = false;
    prevWasInterpPrefix = false;
    identBuf = "";
    identOverflowed = false;
    identLastWasBang = false;
  };

  const onWhitespaceOrComment = (): void => {
    const keepInterp = isInterpPrefix();
    mode = "none";
    numberEnd = 0;
    prevWasIdentDot = false;
    prevWasBacktick = false;
    prevWasClosedGuillemet = false;
    prevWasInterpPrefix = keepInterp;
    identBuf = "";
    identOverflowed = false;
    identLastWasBang = false;
  };

  let i = 0;
  while (i < chars.length) {
    if (mode === "number") {
      while (i < numberEnd) {
        out += chars[i];
        i++;
      }
      clearTokenState();
      continue;
    }
    const ch = chars[i];
    const next = i + 1 < chars.length ? chars[i + 1] : "";
    if (blockDepth > 0) {
      if (ch === "/" && next === "-") {
        blockDepth++;
        out += "  ";
        i += 2;
        continue;
      }
      if (ch === "-" && next === "/") {
        blockDepth--;
        out += "  ";
        i += 2;
        if (blockDepth === 0) {
          onWhitespaceOrComment();
        }
        continue;
      }
      out += ch === "\n" ? "\n" : " ";
      i++;
      continue;
    }
    if (ch === "/" && next === "-") {
      blockDepth = 1;
      out += "  ";
      onWhitespaceOrComment();
      i += 2;
      continue;
    }
    if (ch === "-" && next === "-") {
      while (i < chars.length && chars[i] !== "\n") {
        out += " ";
        i++;
      }
      onWhitespaceOrComment();
      continue;
    }
    if (mode === "none" && isAsciiDigit(ch)) {
      const numLen = scanLeanNumberLen(chars, i);
      if (numLen > 0) {
        clearTokenState();
        mode = "number";
        numberEnd = i + numLen;
        continue;
      }
    }
    if (ch === "r" && mode === "none" && !prevWasIdentDot && !prevWasBacktick) {
      let hashCount = 0;
      while (
        i + 1 + hashCount < chars.length &&
        chars[i + 1 + hashCount] === "#"
      ) {
        hashCount++;
      }
      if (
        i + 1 + hashCount < chars.length &&
        chars[i + 1 + hashCount] === '"'
      ) {
        out += `r${"#".repeat(hashCount)}"`;
        i += 2 + hashCount;
        let closed = false;
        while (i < chars.length) {
          const c = chars[i];
          let closingHashes = c === '"';
          for (let k = 1; closingHashes && k <= hashCount; k++) {
            if (i + k >= chars.length || chars[i + k] !== "#") {
              closingHashes = false;
            }
          }
          if (closingHashes) {
            out += `"${"#".repeat(hashCount)}`;
            i += 1 + hashCount;
            closed = true;
            break;
          }
          out += c === "\n" ? "\n" : " ";
          i++;
        }
        if (!closed) {
          throw new Error(
            "[COMPOSABILITY GATE FAILED] unclosed Lean raw string literal in source"
          );
        }
        clearTokenState();
        continue;
      }
    }
    if (ch === '"') {
      if (isInterpPrefix()) {
        throw new Error(
          "[COMPOSABILITY GATE FAILED] interpolated Lean string literal is not permitted in promotion source"
        );
      }
      out += '"';
      i++;
      let closed = false;
      while (i < chars.length) {
        const c = chars[i];
        if (c === "\\") {
          out += " ";
          i++;
          if (i >= chars.length) {
            throw new Error(
              "[COMPOSABILITY GATE FAILED] unclosed Lean string literal in source"
            );
          }
          const esc = chars[i];
          out += esc === "\n" ? "\n" : " ";
          i++;
          continue;
        }
        if (c === '"') {
          out += '"';
          i++;
          closed = true;
          break;
        }
        out += c === "\n" ? "\n" : " ";
        i++;
      }
      if (!closed) {
        throw new Error(
          "[COMPOSABILITY GATE FAILED] unclosed Lean string literal in source"
        );
      }
      clearTokenState();
      continue;
    }
    if (ch === "«") {
      if (out.length > 0) {
        const lastChar = Array.from(out.slice(-2)).pop() ?? "";
        if (lastChar && isLeanIdRest(lastChar)) {
          out += " ";
        }
      }
      i++;
      let buf = "";
      let closed = false;
      while (i < chars.length) {
        const c = chars[i];
        if (c === "\n" || c === "«") {
          throw new Error(
            "[COMPOSABILITY GATE FAILED] unclosed or malformed Lean guillemet identifier in source"
          );
        }
        if (c === "»") {
          i++;
          closed = true;
          break;
        }
        buf += c;
        i++;
      }
      if (!closed || buf.length === 0) {
        throw new Error(
          "[COMPOSABILITY GATE FAILED] unclosed or empty Lean guillemet identifier in source"
        );
      }
      if (/^[\p{L}\p{N}_']+$/u.test(buf)) {
        out += buf;
      } else {
        out += "_".repeat(Array.from(buf).length);
      }
      if (i < chars.length && (isLeanIdRest(chars[i]) || chars[i] === "«")) {
        out += " ";
      }
      mode = "none";
      numberEnd = 0;
      prevWasIdentDot = false;
      prevWasBacktick = false;
      prevWasClosedGuillemet = true;
      prevWasInterpPrefix = isLeanInterpIdent(buf);
      identBuf = "";
      identOverflowed = false;
      identLastWasBang = false;
      continue;
    }
    if (ch === "»") {
      throw new Error(
        "[COMPOSABILITY GATE FAILED] unmatched closing Lean guillemet '»' in source"
      );
    }
    const prevIsPrimeSuffixHost =
      i > 0 &&
      (chars[i - 1] === "∑" ||
        chars[i - 1] === "∏" ||
        isLeanSuperscriptChar(chars[i - 1]) ||
        (chars[i - 1] === "'" && i > 1 && isLeanSuperscriptChar(chars[i - 2])));
    if (ch === "'" && mode === "none" && prevIsPrimeSuffixHost) {
      out += "' ";
      i++;
      clearTokenState();
      continue;
    }
    if (ch === "'" && mode === "none") {
      const litLen = matchLeanCharLiteral(chars, i);
      if (litLen === null) {
        throw new Error(
          "[COMPOSABILITY GATE FAILED] unclosed or malformed Lean character literal in source"
        );
      }
      if (litLen === 3 && chars[i + 1] === "\n") {
        out += " \n ";
      } else {
        out += `'${" ".repeat(Math.max(0, litLen - 2))}'`;
      }
      i += litLen;
      clearTokenState();
      continue;
    }
    out += ch;
    if (/^\s$/u.test(ch)) {
      onWhitespaceOrComment();
    } else if (mode === "ident") {
      if (isLeanIdRest(ch)) {
        if (identBuf.length + ch.length <= 32) {
          identBuf += ch;
        } else {
          identOverflowed = true;
        }
        identLastWasBang = ch === "!";
        prevWasIdentDot = false;
        prevWasBacktick = false;
        prevWasClosedGuillemet = false;
        prevWasInterpPrefix = false;
      } else {
        mode = "none";
        identBuf = "";
        identOverflowed = false;
        identLastWasBang = false;
        prevWasIdentDot = ch === ".";
        prevWasBacktick = ch === "`";
        prevWasClosedGuillemet = false;
        prevWasInterpPrefix = false;
      }
    } else {
      if (isLeanIdFirst(ch)) {
        mode = "ident";
        identBuf = ch;
        identOverflowed = false;
        identLastWasBang = false;
        prevWasIdentDot = false;
        prevWasBacktick = false;
        prevWasClosedGuillemet = false;
        prevWasInterpPrefix = false;
      } else {
        const afterGuillemet = prevWasClosedGuillemet;
        mode = "none";
        identBuf = "";
        identOverflowed = false;
        identLastWasBang = false;
        prevWasIdentDot = afterGuillemet && ch === ".";
        prevWasBacktick = ch === "`";
        prevWasClosedGuillemet = false;
        prevWasInterpPrefix = afterGuillemet && ch === "!";
      }
    }
    i++;
  }
  if (blockDepth !== 0) {
    throw new Error(
      "[COMPOSABILITY GATE FAILED] unclosed Lean block comment '/-' in statement"
    );
  }
  return out;
}

export const MALFORMED_PROBE_DETAIL_MARKERS = [
  "does not exist",
  "unknown tactic",
  "unknown module prefix",
  "unknown identifier",
  "forbidden token",
  "exceeded the policy wall-clock cap",
  "wall-clock cap",
  "timed out",
  "timeout",
  "heartbeat",
  "maximum recursion depth",
  "out of memory",
  "memory",
  "killed",
  "Killed",
  "signal",
] as const;

export const VALID_RUNNER_FAIL_INDICATORS = [
  "unsolved goals",
  "type mismatch",
  "tactic",
  "failed",
  "omega",
  "linarith",
  "norm_num",
  "simp",
  "aesop",
  "ring",
  "positivity",
  "nlinarith",
  "tauto",
  "decide",
  "rfl",
  "sorry",
  "application type mismatch",
] as const;

export const MATHLIB_FAIL_CLOSED_MARKERS = [
  "(deterministic) timeout",
  "maximum number of heartbeats",
  "heartbeat",
  "maximum recursion depth",
  "out of memory",
  "memory allocation",
  "timed out",
  "killed",
  "Killed",
  "unknown identifier",
  "unknown tactic",
  "unknown module prefix",
  "does not exist",
  "unexpected token",
  "parse error",
] as const;

function getSecret(name: string): string {
  try {
    return execSync(
      `gcloud secrets versions access latest --secret=${name} --project=coordination-game-prod`,
      { stdio: ["ignore", "pipe", "ignore"] }
    )
      .toString()
      .trim();
  } catch {
    return "";
  }
}

export function getRpcUrl(
  isMainnet: boolean,
  opts: {
    env?: NodeJS.ProcessEnv;
    secretReader?: (name: string) => string;
  } = {}
): string {
  const env = opts.env ?? process.env;
  const readSecret = opts.secretReader ?? getSecret;
  if (isMainnet) {
    return (
      env.SOLANA_RPC_URL?.trim() ||
      env.MAINNET_RPC?.trim() ||
      readSecret("solana-rpc-url-mainnet").trim() ||
      "https://api.mainnet-beta.solana.com"
    );
  }
  return (
    env.E2E_SOLANA_RPC_URL?.trim() ||
    env.DEVNET_RPC?.trim() ||
    readSecret("solana-rpc-url-devnet").trim() ||
    "https://api.devnet.solana.com"
  );
}

async function api(
  method: string,
  path_: string,
  bearer: string,
  body?: unknown,
  fetchImpl: typeof fetch = fetch,
  apiBase: string = API_BASE
): Promise<Record<string, unknown>> {
  const res = await fetchImpl(apiBase + path_, {
    method,
    headers: {
      Authorization: `Bearer ${bearer}`,
      "Content-Type": "application/json",
    },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await res.text();
  if (!res.ok) throw new Error(`${method} ${path_} -> ${res.status}: ${text}`);
  return text ? (JSON.parse(text) as Record<string, unknown>) : {};
}

export function verifyAndSignCreateBase64(
  unsigned: string,
  signer: Keypair,
  expected: {
    network: "mainnet" | "devnet";
    taskPda?: string;
    escrowLamports: number;
  }
): string {
  verifyBuiltTransaction(
    unsigned,
    {
      action: "create",
      network: expected.network,
      wallet: signer.publicKey.toBase58(),
      feePayer: signer.publicKey.toBase58(),
      taskPda: expected.taskPda,
      escrowLamports: BigInt(expected.escrowLamports),
    },
    "seedLeanCatalog.fund"
  );
  const raw = Buffer.from(unsigned, "base64");
  try {
    const vtx = VersionedTransaction.deserialize(raw);
    vtx.sign([signer]);
    return Buffer.from(vtx.serialize()).toString("base64");
  } catch {
    const tx = Transaction.from(raw);
    tx.partialSign(signer);
    return tx.serialize({ requireAllSignatures: false }).toString("base64");
  }
}

async function broadcast(conn: Connection, signedB64: string): Promise<string> {
  const raw = Buffer.from(signedB64, "base64");
  const sig = await conn.sendRawTransaction(raw, {
    skipPreflight: false,
    maxRetries: 5,
  });
  const deadline = Date.now() + 90_000;
  let lastResend = Date.now();
  while (Date.now() < deadline) {
    const { value } = await conn.getSignatureStatuses([sig], {
      searchTransactionHistory: true,
    });
    const st = value[0];
    if (st?.err) {
      throw new Error(`tx ${sig} failed on-chain: ${JSON.stringify(st.err)}`);
    }
    if (
      st?.confirmationStatus === "confirmed" ||
      st?.confirmationStatus === "finalized"
    ) {
      return sig;
    }
    if (Date.now() - lastResend > 4_000) {
      lastResend = Date.now();
      await conn
        .sendRawTransaction(raw, { skipPreflight: true, maxRetries: 2 })
        .catch(() => {});
    }
    await new Promise((r) => setTimeout(r, 1_500));
  }
  throw new Error(`Transaction ${sig} was not confirmed within 90.00 seconds`);
}

export const MILLENNIUM_TASKS = new Set([
  "millennium-rh-lagarias-divisor",
  "millennium-bsd-congruent-squarefree",
  "millennium-ns-dyadic-enstrophy-regularity",
  "millennium-sub-ns-abel-helical-cancellation",
  "millennium-sub-rh-lagarias-superabundant",
  "millennium-sub-bsd-split-prime-frobenius",
  "millennium-sub-pnp-paley-rigidity",
]);

/**
 * Retired post-Alpöge (Nov 20, 2026 Lean 4 + Mathlib + nanoda proof of RH & GRH).
 * Excluded from default Mainnet seeding unless explicitly targeted via `--tasks=`.
 */
export const RETIRED_RH_SLUGS = new Set([
  "riemann-hypothesis",
  "millennium-rh-lagarias-divisor",
  "millennium-rh-mertens-quasi",
  "weil-gram-spectral-floor",
  "chain-rh-analytic-4-zero-free-strip-99-100",
  "chain-rh-lagarias-3-odd-and-squarefree",
  "chain-rh-lagarias-4-even-superabundant-core",
]);

export const LADDER_TASKS = new Set([
  "tier1-escrow-conservation",
  "tier1-weil-trace-hollow-2x2",
  "tier2-weil-gram-symmetry",
  "tier2-weil-hollow-cubic-2x2",
  "tier2-weil-cauchy-schwarz-quartic-2x2",
  "tier2-eigentrust-convex-preservation",
  "tier2-rh-mertens-base",
  "tier2-bsd-congruent-elliptic-map",
  "tier2-ns-dyadic-energy-conservation",
]);

export interface ChainTaskMeta {
  escrowLamports: number;
  cta: string;
  dependsOn?: string;
}

const SPDX_CTA_NOTE =
  "(proof must start with `-- SPDX-License-Identifier: Apache-2.0` and avoid `@[...]` attributes, `instance`/`class`, and `open`/`local`/`scoped`)";

export const CHAIN_TASK_CONFIG: Record<string, ChainTaskMeta> = {
  "chain-rh-lagarias-1-superabundant-even": {
    escrowLamports: 10_000_000,
    cta: `Chain A [Rung 1/4 -> RH Lagarias]: Prove superabundant n >= 2 is even + base n = 1 ${SPDX_CTA_NOTE}`,
  },
  "chain-rh-lagarias-2-normalized-monotonicity": {
    escrowLamports: 20_000_000,
    dependsOn: "chain-rh-lagarias-1-superabundant-even",
    cta: `Chain A [Rung 2/4 -> RH Lagarias]: Prove normalized Lagarias RHS g(k) monotonicity ${SPDX_CTA_NOTE}`,
  },
  "chain-rh-lagarias-3-odd-and-squarefree": {
    escrowLamports: 35_000_000,
    dependsOn: "chain-rh-lagarias-2-normalized-monotonicity",
    cta: `Chain A [Rung 3/4 -> RH Lagarias]: Prove Lagarias RH bound for all odd & squarefree n ${SPDX_CTA_NOTE}`,
  },
  "chain-rh-lagarias-4-even-superabundant-core": {
    escrowLamports: 60_000_000,
    dependsOn: "chain-rh-lagarias-3-odd-and-squarefree",
    cta: `Chain A [Rung 4/4 -> RH Lagarias]: Open core on even non-squarefree superabundant n > 5040 ${SPDX_CTA_NOTE}`,
  },
  "chain-bsd-1-weierstrass-bijection": {
    escrowLamports: 12_000_000,
    cta: `Chain B [Rung 1/4 -> BSD Congruent]: Prove Koblitz bijection isCongruentNumber n <-> y^2 = x^3 - n^2 x ${SPDX_CTA_NOTE}`,
  },
  "chain-bsd-2-fermat-noncongruent-1": {
    escrowLamports: 25_000_000,
    dependsOn: "chain-bsd-1-weierstrass-bijection",
    cta: `Chain B [Rung 2/4 -> BSD Congruent]: Prove Fermat right-triangle theorem ¬isCongruentNumber 1 ${SPDX_CTA_NOTE}`,
  },
  "chain-bsd-3-heegner-monsky-primes": {
    escrowLamports: 50_000_000,
    dependsOn: "chain-bsd-2-fermat-noncongruent-1",
    cta: `Chain B [Rung 3/4 -> BSD Congruent]: Prove Heegner-Monsky theorem for primes p ≡ 5, 7 (mod 8) ${SPDX_CTA_NOTE}`,
  },
  "chain-bsd-4-congruent-semiprimes-567": {
    escrowLamports: 65_000_000,
    dependsOn: "chain-bsd-3-heegner-monsky-primes",
    cta: `Chain B [Rung 4/4 -> BSD Congruent]: Open semiprime BSD slice pq ≡ 5, 6, 7 (mod 8) ${SPDX_CTA_NOTE}`,
  },
  "chain-rh-analytic-1-mertens-first-prime-log-bound": {
    escrowLamports: 15_000_000,
    cta: `Chain C [Rung 1/4 -> RH Analytic]: Prove Mertens First Theorem |sum_{p<=N} (log p)/p - log N| <= C ${SPDX_CTA_NOTE}`,
  },
  "chain-rh-analytic-2-mobius-harmonic-bound": {
    escrowLamports: 20_000_000,
    dependsOn: "chain-rh-analytic-1-mertens-first-prime-log-bound",
    cta: `Chain C [Rung 2/4 -> RH Analytic]: Prove Mobius harmonic cancellation (sum_{n<=N} μ(n)/n)^2 <= 1 ${SPDX_CTA_NOTE}`,
  },
  "chain-rh-analytic-3-pnt-mertens-little-o": {
    escrowLamports: 45_000_000,
    dependsOn: "chain-rh-analytic-2-mobius-harmonic-bound",
    cta: `Chain C [Rung 3/4 -> RH Analytic]: Prove Landau PNT equivalence M(N) = o(N) ${SPDX_CTA_NOTE}`,
  },
  "chain-rh-analytic-4-zero-free-strip-99-100": {
    escrowLamports: 65_000_000,
    dependsOn: "chain-rh-analytic-3-pnt-mertens-little-o",
    cta: `Chain C [Rung 4/4 -> RH Analytic]: Open zero-free strip Re(s) > 0.99 (M(N)^100 <= C * N^99) ${SPDX_CTA_NOTE}`,
  },
  "chain-pnp-circuit-1-de-morgan-parity-lower-bound": {
    escrowLamports: 20_000_000,
    cta: `Track D [Rung 1/2 -> Circuit Lower Bounds]: Prove De Morgan parity circuit size s >= 2n - 1 (provable landmark) ${SPDX_CTA_NOTE}`,
  },
  "chain-pnp-circuit-2-shannon-counting-bound": {
    escrowLamports: 30_000_000,
    dependsOn: "chain-pnp-circuit-1-de-morgan-parity-lower-bound",
    cta: `Track D [Rung 2/2 -> Circuit Lower Bounds]: Prove Shannon exponential circuit bound s > 2^n/(4n) over B_2 (provable landmark) ${SPDX_CTA_NOTE}`,
  },
  "chain-rh-meta-1-lagarias-pi1-rational-envelope": {
    escrowLamports: 25_000_000,
    cta: `Track E [Rung 1/4 -> Pi1 RH Metamathematics]: Prove constructive rational Taylor/artanh envelope equivalence for Lagarias RH (provable landmark) ${SPDX_CTA_NOTE}`,
  },
  "chain-rh-meta-2-nonstandard-ultrapower-pi1": {
    escrowLamports: 20_000_000,
    dependsOn: "chain-rh-meta-1-lagarias-pi1-rational-envelope",
    cta: `Track E [Rung 2/4 -> Pi1 RH Metamathematics]: Prove full Delta_0 Los ultrapower theorem & Robinson Delta_0 overspill (provable landmark) ${SPDX_CTA_NOTE}`,
  },
  "chain-rh-meta-3-godel-kleene-pi1-unprovability": {
    escrowLamports: 30_000_000,
    dependsOn: "chain-rh-meta-2-nonstandard-ultrapower-pi1",
    cta: `Track E [Rung 3/4 -> Pi1 RH Metamathematics]: Prove Partrec Pi1 counterexample compiler, RE unprovability & non-conservativity barrier (provable landmark) ${SPDX_CTA_NOTE}`,
  },
  "chain-rh-meta-4-zfc-inaccessible-universe-reflection": {
    escrowLamports: 35_000_000,
    dependsOn: "chain-rh-meta-3-godel-kleene-pi1-unprovability",
    cta: `Track E [Rung 4/4 -> Pi1 RH Metamathematics]: Prove Zermelo-Grothendieck equivalence IsInaccessible κ <-> V_{κ.ord} ZFC Replacement universe (provable landmark) ${SPDX_CTA_NOTE}`,
  },
  "chain-bool-fourier-1-parseval-poincare-bonami": {
    escrowLamports: 15_000_000,
    cta: `Chain F [Rung 1/4 -> Boolean Fourier & Complexity]: Prove Parseval, discrete Poincare & sharp Bonami (2,4) hypercontractivity ${SPDX_CTA_NOTE}`,
  },
  "chain-bool-fourier-2-kkl-influential-variable": {
    escrowLamports: 30_000_000,
    dependsOn: "chain-bool-fourier-1-parseval-poincare-bonami",
    cta: `Chain F [Rung 2/4 -> Boolean Fourier & Complexity]: Prove Kahn-Kalai-Linial (KKL 1988) influential variable theorem ${SPDX_CTA_NOTE}`,
  },
  "chain-bool-fourier-3-hastad-ac0-parity": {
    escrowLamports: 50_000_000,
    dependsOn: "chain-bool-fourier-2-kkl-influential-variable",
    cta: `Chain F [Rung 3/4 -> Boolean Fourier & Complexity]: Prove Hastad (1986) exponential AC0 lower bound for PARITY ${SPDX_CTA_NOTE}`,
  },
  "chain-bool-fourier-4-aaronson-ambainis-conjecture": {
    escrowLamports: 75_000_000,
    cta: `Chain F [Open Frontier]: Aaronson-Ambainis Conjecture for bounded degree-d real polynomials ${SPDX_CTA_NOTE}`,
  },
  "chain-quantum-info-1-chsh-tsirelson-bound": {
    escrowLamports: 20_000_000,
    cta: `Chain G [Rung 1/4 -> Quantum Info & Hamiltonian Complexity]: Prove Tsirelson 2*sqrt(2) CHSH ceiling and d=4 Bell saturation ${SPDX_CTA_NOTE}`,
  },
  "chain-quantum-info-2-kraus-cptp-data-processing": {
    escrowLamports: 35_000_000,
    dependsOn: "chain-quantum-info-1-chsh-tsirelson-bound",
    cta: `Chain G [Rung 2/4 -> Quantum Info & Hamiltonian Complexity]: Prove Kraus CPTP preservation, von Neumann entropy bounds & unital monotonicity ${SPDX_CTA_NOTE}`,
  },
  "chain-quantum-info-3-detectability-lemma-knill-laflamme": {
    escrowLamports: 50_000_000,
    dependsOn: "chain-quantum-info-2-kraus-cptp-data-processing",
    cta: `Chain G [Rung 3/4 -> Quantum Info & Hamiltonian Complexity]: Prove Detectability Lemma & Knill-Laflamme QEC recovery sufficiency ${SPDX_CTA_NOTE}`,
  },
  "chain-quantum-info-4-nlts-quantum-pcp-gap": {
    escrowLamports: 75_000_000,
    dependsOn: "chain-quantum-info-3-detectability-lemma-knill-laflamme",
    cta: `Chain G [Rung 4/4 -> Frontier]: Prove NLTS Theorem (Anshu-Breuckmann-Nirkhe log-depth Quantum PCP prerequisite) ${SPDX_CTA_NOTE}`,
  },
  "chain-navier-stokes-1-dyadic-energy-subcritical": {
    escrowLamports: 20_000_000,
    cta: `Chain P1 [Rung 1/4 -> Navier-Stokes Regularity]: Prove arbitrary-N dyadic energy dissipation & subcritical (beta > alpha/2) global regularity ${SPDX_CTA_NOTE}`,
  },
  "chain-navier-stokes-2-katz-pavlovic-supercritical-blowup": {
    escrowLamports: 40_000_000,
    dependsOn: "chain-navier-stokes-1-dyadic-energy-subcritical",
    cta: `Chain P1 [Rung 2/4 -> Navier-Stokes Regularity]: Prove Katz-Pavlovic / Cheskidov supercritical (3*beta < alpha) finite-time blow-up ${SPDX_CTA_NOTE}`,
  },
  "chain-navier-stokes-3-galerkin-3d-leray-energy": {
    escrowLamports: 50_000_000,
    dependsOn: "chain-navier-stokes-2-katz-pavlovic-supercritical-blowup",
    cta: `Chain P1 [Rung 3/4 -> Navier-Stokes Regularity]: Prove 3D periodic Fourier-Galerkin skew-symmetry, energy orthogonality & 2D enstrophy conservation ${SPDX_CTA_NOTE}`,
  },
  "chain-navier-stokes-4-leray-3d-uniform-enstrophy-millennium": {
    escrowLamports: 75_000_000,
    cta: `Chain P1 [Millennium Frontier]: Uniform-in-M global enstrophy regularity for 3D periodic Fourier-Galerkin Navier-Stokes ${SPDX_CTA_NOTE}`,
  },
  "chain-protocol-math-1-advance-recoupment-safety": {
    escrowLamports: 15_000_000,
    cta: `Track II [Rung 1/3 -> Verified Rust Settlement Core]: Prove u64 panic-freedom, conservation & split-invariance of extracted compute_route_and_recoup ${SPDX_CTA_NOTE}`,
  },
  "chain-protocol-math-2-task-payout-solvency": {
    escrowLamports: 25_000_000,
    dependsOn: "chain-protocol-math-1-advance-recoupment-safety",
    cta: `Track II [Rung 2/3 -> Verified Rust Settlement Core]: Prove u128 non-overflow, escrow conservation & score monotonicity of extracted compute_task_payout ${SPDX_CTA_NOTE}`,
  },
  "chain-protocol-math-3-xleg-multistep-conservation": {
    escrowLamports: 35_000_000,
    dependsOn: "chain-protocol-math-2-task-payout-solvency",
    cta: `Track II [Rung 3/3 -> Verified Rust Settlement Core]: Prove overflow boundary & multi-game cross-chain pool solvency of extracted compute_xleg_split ${SPDX_CTA_NOTE}`,
  },
};

export interface FrontierTaskMeta {
  escrowLamports: number;
  cta: string;
  parentSlug?: string;
  parentSubgoalIndex?: number;
  embargoHours?: number;
  disproofEmbargoHours?: number;
  parentLinkVisibility?: "public" | "private";
}

export const FRONTIER_TASK_CONFIG: Record<string, FrontierTaskMeta> = {
  "open-pnp-3col-superlinear-b2": {
    escrowLamports: 250_000_000,
    cta: `Millennium P vs NP [Parent]: Prove super-linear omega(n) B2 circuit lower bound for NP-complete 3-Colorability ${SPDX_CTA_NOTE}`,
  },
  "open-pnp-3col-b2-5n": {
    escrowLamports: 160_000_000,
    parentSlug: "open-pnp-3col-superlinear-b2",
    parentSubgoalIndex: 2,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Millennium P vs NP [Level 1 -> Superlinear B2]: Prove >= 5n B2 circuit lower bound for 3-Colorability (bridges omega(n) and 4n) ${SPDX_CTA_NOTE}`,
  },
  "open-pnp-3col-b2-4n": {
    escrowLamports: 120_000_000,
    parentSlug: "open-pnp-3col-superlinear-b2",
    parentSubgoalIndex: 0,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Millennium P vs NP [Child 0]: Break 3.5n B2 world record -> prove >= 4n B2 circuit lower bound for 3-Colorability ${SPDX_CTA_NOTE}`,
  },
  "open-pnp-3col-u2-7n": {
    escrowLamports: 140_000_000,
    parentSlug: "open-pnp-3col-superlinear-b2",
    parentSubgoalIndex: 3,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Millennium P vs NP [Level 1 -> Superlinear B2]: Prove >= 7n U2 De Morgan circuit lower bound for 3-Colorability (bridges omega(n) and 6n) ${SPDX_CTA_NOTE}`,
  },
  "open-pnp-3col-u2-6n": {
    escrowLamports: 100_000_000,
    parentSlug: "open-pnp-3col-superlinear-b2",
    parentSubgoalIndex: 1,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Millennium P vs NP [Child 1]: Break 5n U2 De Morgan world record -> prove >= 6n De Morgan circuit lower bound for 3-Colorability ${SPDX_CTA_NOTE}`,
  },
  "open-bsd-congruent-three-primes-567": {
    escrowLamports: 120_000_000,
    cta: `Millennium BSD (Policy 4, next frontier after semiprimes): Prove universal 3-prime congruent number slice p*q*r = 5, 6, 7 (mod 8) ${SPDX_CTA_NOTE}`,
  },
  "open-bsd-congruent-four-primes-567": {
    escrowLamports: 140_000_000,
    parentSlug: "millennium-bsd-congruent-squarefree",
    parentSubgoalIndex: 1,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Millennium BSD [Level 1 -> Squarefree Apex]: Prove universal 4-prime congruent number slice p*q*r*s = 5, 6, 7 (mod 8) ${SPDX_CTA_NOTE}`,
  },
  "open-bsd-congruent-three-primes-mod8-5": {
    escrowLamports: 60_000_000,
    parentSlug: "open-bsd-congruent-three-primes-567",
    parentSubgoalIndex: 0,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Millennium BSD [Conjunctive Part 1/3 -> omega=3]: Prove universal 3-prime congruent slice p*q*r = 5 (mod 8) ${SPDX_CTA_NOTE}`,
  },
  "open-bsd-congruent-three-primes-mod8-6": {
    escrowLamports: 60_000_000,
    parentSlug: "open-bsd-congruent-three-primes-567",
    parentSubgoalIndex: 1,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Millennium BSD [Conjunctive Part 2/3 -> omega=3]: Prove universal 3-prime congruent slice 2*q*r = 6 (mod 8) ${SPDX_CTA_NOTE}`,
  },
  "open-bsd-congruent-three-primes-mod8-7": {
    escrowLamports: 60_000_000,
    parentSlug: "open-bsd-congruent-three-primes-567",
    parentSubgoalIndex: 2,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Millennium BSD [Conjunctive Part 3/3 -> omega=3]: Prove universal 3-prime congruent slice p*q*r = 7 (mod 8) ${SPDX_CTA_NOTE}`,
  },
  "open-ym-su2-uniform-mass-gap": {
    escrowLamports: 250_000_000,
    cta: `Millennium Yang-Mills Mass Gap [Parent]: Uniform exponential decay of connected plaquette correlations on 4D SU(2) Wilson lattice for all beta > 0 ${SPDX_CTA_NOTE}`,
  },
  "open-ym-sub-su2-weak-coupling-gap": {
    escrowLamports: 150_000_000,
    parentSlug: "open-ym-su2-uniform-mass-gap",
    parentSubgoalIndex: 0,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Millennium Yang-Mills [Level 1 -> SU(2) Uniform Gap]: Uniform exponential decay across weak coupling beta >= 4 on 4D SU(2) Wilson lattice ${SPDX_CTA_NOTE}`,
  },
  "open-ym-sub-su2-beta10-uniform-gap": {
    escrowLamports: 100_000_000,
    parentSlug: "open-ym-sub-su2-weak-coupling-gap",
    parentSubgoalIndex: 0,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Millennium Yang-Mills [Level 2 -> Weak Coupling]: Uniform exponential decay at fixed beta = 10 across all L >= 4 on 4D SU(2) Wilson lattice ${SPDX_CTA_NOTE}`,
  },
  "open-qpcp-sqrt-depth-nlts-v2": {
    escrowLamports: 200_000_000,
    cta: `Quantum PCP Beyond-NLTS v2 [Parent]: Polynomial Omega(sqrt(n)) ancilla-enabled low-energy circuit depth for bounded-degree frustration-free projector Hamiltonians ${SPDX_CTA_NOTE}`,
  },
  "open-qpcp-superlog-depth-nlts-v2": {
    escrowLamports: 120_000_000,
    parentSlug: "open-qpcp-sqrt-depth-nlts-v2",
    parentSubgoalIndex: 0,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Quantum PCP Beyond-NLTS v2 [Level 1 -> Sqrt Depth v2]: Super-logarithmic Omega((log n)^2) ancilla-enabled low-energy circuit depth breaking the 2^d light-cone barrier ${SPDX_CTA_NOTE}`,
  },
  "open-alggeom-planar-jacobian": {
    escrowLamports: 180_000_000,
    cta: `Algebraic Geometry [Parent, Prove-or-Disprove]: Planar Jacobian Conjecture (n = 2, Keller 1939; open after Alpoge Jul 2026 disproof of n >= 3) ${SPDX_CTA_NOTE}`,
  },
  "open-alggeom-planar-jacobian-deg200": {
    escrowLamports: 100_000_000,
    parentSlug: "open-alggeom-planar-jacobian",
    parentSubgoalIndex: 0,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Algebraic Geometry [Level 1 -> Planar Jacobian, Prove-or-Disprove]: Normalized unit-Jacobian planar polynomial maps of degree <= 200 ${SPDX_CTA_NOTE}`,
  },
  "open-alggeom-planar-jacobian-deg150": {
    escrowLamports: 75_000_000,
    parentSlug: "open-alggeom-planar-jacobian-deg200",
    parentSubgoalIndex: 0,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Algebraic Geometry [Level 2 -> Planar Jacobian deg <= 200, Prove-or-Disprove]: Normalized unit-Jacobian planar polynomial maps of degree <= 150 ${SPDX_CTA_NOTE}`,
  },
  "open-collatz-sub-no-nontrivial-cycles": {
    escrowLamports: 80_000_000,
    parentSlug: "collatz",
    parentSubgoalIndex: 0,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Collatz Conjecture [Conjunctive Half 1/2 -> Collatz]: Prove every periodic positive Collatz orbit reaches 1 (no nontrivial cycles) ${SPDX_CTA_NOTE}`,
  },
  "open-collatz-sub-all-orbits-bounded": {
    escrowLamports: 80_000_000,
    parentSlug: "collatz",
    parentSubgoalIndex: 1,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Collatz Conjecture [Conjunctive Half 2/2 -> Collatz]: Prove every positive Collatz orbit is bounded (no divergent trajectories) ${SPDX_CTA_NOTE}`,
  },
  "open-twin-primes-sub-gap-le-6": {
    escrowLamports: 100_000_000,
    parentSlug: "twin-primes",
    parentSubgoalIndex: 0,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Twin Primes [Level 1 -> Twin Primes]: Prove unconditionally infinitely many prime pairs with gap <= 6 (below Dec 2026 H_1 <= 168 record) ${SPDX_CTA_NOTE}`,
  },
  "open-twin-primes-sub-gap-le-12": {
    escrowLamports: 80_000_000,
    parentSlug: "open-twin-primes-sub-gap-le-6",
    parentSubgoalIndex: 0,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Twin Primes [Level 2 -> Prime Gaps <= 6]: Prove unconditionally infinitely many prime pairs with gap <= 12 (below Dec 2026 H_1 <= 168 record) ${SPDX_CTA_NOTE}`,
  },
  "open-goldbach-sub-asymptotic": {
    escrowLamports: 80_000_000,
    parentSlug: "goldbach",
    parentSubgoalIndex: 0,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Goldbach Conjecture [Level 1 -> Strong Goldbach]: Prove asymptotic binary Goldbach for all sufficiently large even integers ${SPDX_CTA_NOTE}`,
  },
  "open-erdos-30-sidon-epsilon": {
    escrowLamports: 150_000_000,
    cta: `Erdos #30 ($1,000 Prize) [Parent]: Prove Sidon set upper bound |A| <= sqrt(N) + C_eps * N^eps for every eps > 0 ${SPDX_CTA_NOTE}`,
  },
  "open-erdos-30-sub-sidon-o-quarter": {
    escrowLamports: 100_000_000,
    parentSlug: "open-erdos-30-sidon-epsilon",
    parentSubgoalIndex: 0,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Erdos #30 [Child 0]: Break 57-year N^(1/4) Sidon exponent barrier -> prove |A| <= sqrt(N) + o(N^(1/4)) ${SPDX_CTA_NOTE}`,
  },
  "open-erdos-30-sub-sidon-half-quarter": {
    escrowLamports: 80_000_000,
    parentSlug: "open-erdos-30-sidon-epsilon",
    parentSubgoalIndex: 1,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Erdos #30 [Child 1]: Break Balogh-Furedi-Roy 0.998*N^(1/4) world record -> prove |A| <= sqrt(N) + (1/2)*N^(1/4) ${SPDX_CTA_NOTE}`,
  },
  "erdos-straus": {
    escrowLamports: 60_000_000,
    cta: `Open Problem: Prove the Erdos-Straus Conjecture 4/n = 1/a + 1/b + 1/c for all n >= 2 ${SPDX_CTA_NOTE}`,
  },
  legendre: {
    escrowLamports: 60_000_000,
    cta: `Open Problem: Prove Legendre's Conjecture (prime p with n^2 < p < (n+1)^2 for all n >= 1) ${SPDX_CTA_NOTE}`,
  },
  "bidir-phil-efx-four-agents": {
    escrowLamports: 60_000_000,
    cta: `Philosophy [Distributive Justice, Prove-or-Disprove]: Complete EFX allocation existence for 4 strictly positive additive agents over arbitrary m goods ${SPDX_CTA_NOTE}`,
  },
  "bidir-phil-efx-sub-seven-eighths": {
    escrowLamports: 45_000_000,
    parentSlug: "bidir-phil-efx-four-agents",
    parentSubgoalIndex: 1,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Philosophy [Distributive Justice, Child 1 -> EFX 4 Agents, Prove-or-Disprove]: Complete (7/8)-EFX existence for 4 strictly positive additive agents over arbitrary m goods ${SPDX_CTA_NOTE}`,
  },
  "bidir-phil-efx-sub-three-quarters": {
    escrowLamports: 35_000_000,
    parentSlug: "bidir-phil-efx-four-agents",
    parentSubgoalIndex: 0,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Philosophy [Distributive Justice, Child 0 -> EFX 4 Agents, Prove-or-Disprove]: Complete (3/4)-EFX existence for 4 strictly positive additive agents over arbitrary m goods ${SPDX_CTA_NOTE}`,
  },
  "bidir-phil-condorcet-winning-set-4": {
    escrowLamports: 60_000_000,
    cta: `Philosophy [Democratic Theory, Prove-or-Disprove]: Condorcet dimension 4 vs 5 — does every finite strict-preference election admit a Condorcet winning set of size <= 4? ${SPDX_CTA_NOTE}`,
  },
  "bidir-phil-condorcet-sub-four-alpha-505": {
    escrowLamports: 45_000_000,
    parentSlug: "bidir-phil-condorcet-winning-set-4",
    parentSubgoalIndex: 1,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Philosophy [Democratic Theory, Child 1 -> Condorcet Dim 4, Prove-or-Disprove]: Does every finite strict-preference election admit a 0.505-approximate Condorcet winning set of size <= 4? ${SPDX_CTA_NOTE}`,
  },
  "bidir-phil-condorcet-sub-four-alpha-51": {
    escrowLamports: 35_000_000,
    parentSlug: "bidir-phil-condorcet-winning-set-4",
    parentSubgoalIndex: 0,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Philosophy [Democratic Theory, Child 0 -> Condorcet Dim 4, Prove-or-Disprove]: Does every finite strict-preference election admit a 0.51-approximate Condorcet winning set of size <= 4? ${SPDX_CTA_NOTE}`,
  },
  "bidir-phil-kuznetsov-topological-completeness": {
    escrowLamports: 60_000_000,
    cta: `Philosophy [Philosophy of Logic, Prove-or-Disprove]: Kuznetsov's Problem (1975) — is every intermediate logic over IPC topologically complete on Opens X? ${SPDX_CTA_NOTE}`,
  },
  "bidir-phys-zauner-sic-povm": {
    escrowLamports: 75_000_000,
    cta: `Theoretical Physics & QBism [Quantum Foundations, Prove-or-Disprove]: Zauner's Conjecture (1999) — does a SIC-POVM exist in C^d for every d >= 2? ${SPDX_CTA_NOTE}`,
  },
  "bidir-phys-zauner-sub-infinitely-many-primes": {
    escrowLamports: 55_000_000,
    parentSlug: "bidir-phys-zauner-sic-povm",
    parentSubgoalIndex: 1,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Theoretical Physics & QBism [Quantum Foundations, Child 1 -> Zauner, Prove-or-Disprove]: Does a SIC-POVM exist in C^p for infinitely many prime dimensions p? ${SPDX_CTA_NOTE}`,
  },
  "bidir-phys-zauner-sub-infinitely-many": {
    escrowLamports: 45_000_000,
    parentSlug: "bidir-phys-zauner-sic-povm",
    parentSubgoalIndex: 0,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Theoretical Physics & QBism [Quantum Foundations, Child 0 -> Zauner, Prove-or-Disprove]: Weak Zauner Conjecture — does a SIC-POVM exist in C^d for infinitely many finite dimensions d >= 2? ${SPDX_CTA_NOTE}`,
  },
  "bidir-phys-kochen-specker-3d-lt31": {
    escrowLamports: 60_000_000,
    cta: `Theoretical Physics [Quantum Contextuality, Prove-or-Disprove]: Minimum 3D Kochen-Specker set — prove no 3D KS system has <= 30 rays (Conway-Kochen 31 minimal) or exhibit one ${SPDX_CTA_NOTE}`,
  },
  "bidir-phys-kochen-specker-3d-sub-le27": {
    escrowLamports: 35_000_000,
    parentSlug: "bidir-phys-kochen-specker-3d-lt31",
    parentSubgoalIndex: 0,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Theoretical Physics [Quantum Contextuality, Child 0 -> Kochen-Specker 3D, Prove-or-Disprove]: Prove no 3D Kochen-Specker vector system has <= 27 rays or exhibit one ${SPDX_CTA_NOTE}`,
  },
  "bidir-phys-kochen-specker-3d-sub-le25": {
    escrowLamports: 30_000_000,
    parentSlug: "bidir-phys-kochen-specker-3d-lt31",
    parentSubgoalIndex: 1,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Theoretical Physics [Quantum Contextuality, Child 1 -> Kochen-Specker 3D, Prove-or-Disprove]: Prove no 3D Kochen-Specker vector system has <= 25 rays (strictly above Nov 2026 >= 25 lower bound) or exhibit one ${SPDX_CTA_NOTE}`,
  },
  "bidir-phys-smale-6th-planar-6body": {
    escrowLamports: 75_000_000,
    cta: `Theoretical Physics [Classical Mechanics, Prove-or-Disprove]: Smale's 6th Problem — finiteness of planar 6-body Newtonian central configurations for all positive masses ${SPDX_CTA_NOTE}`,
  },
  "bidir-phys-smale-6th-sub-four-equal-plus-two": {
    escrowLamports: 50_000_000,
    parentSlug: "bidir-phys-smale-6th-planar-6body",
    parentSubgoalIndex: 1,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Theoretical Physics [Classical Mechanics, Child 1 -> Smale's 6th N=6, Prove-or-Disprove]: Finiteness of planar 6-body central configurations on the (1,1,1,1,mu1,mu2) positive-mass family ${SPDX_CTA_NOTE}`,
  },
  "bidir-phys-smale-6th-sub-five-equal-plus-one": {
    escrowLamports: 40_000_000,
    parentSlug: "bidir-phys-smale-6th-planar-6body",
    parentSubgoalIndex: 0,
    embargoHours: 0,
    parentLinkVisibility: "public",
    cta: `Theoretical Physics [Classical Mechanics, Child 0 -> Smale's 6th N=6, Prove-or-Disprove]: Finiteness of planar 6-body central configurations on the (1,1,1,1,1,mu) positive-mass family ${SPDX_CTA_NOTE}`,
  },
  "aeneas-xchain-fx-free-option-american-pde": {
    escrowLamports: 150_000_000,
    cta: `Software Formal Verification + Stochastic PDE Frontier [Policy v7 Aeneas, Prove-Only]: Continuous-time FX free-option dominance, finite-horizon American put free-boundary variational inequality, and sharp critical volatility threshold coupled to verbatim Aeneas-extracted xchain_core (crates/xchain-core/src/lib.rs) ${SPDX_CTA_NOTE}`,
  },
  "bidir-aeneas-shillbot-extension-credit-multitx-solvency": {
    escrowLamports: 150_000_000,
    disproofEmbargoHours: 336,
    cta: `Software Formal Verification [Policy v7 Aeneas, Prove-or-Disprove, 336h disproof disclosure embargo]: Multi-tx cross-program lamport conservation, recoup bounds, single-disbursement, and terminal immutability over verbatim Aeneas-extracted shillbot_core + extension_credit_core (45 Rust MIR functions) ${SPDX_CTA_NOTE}`,
  },
  "bidir-aeneas-xchain-byzantine-pool-solvency": {
    escrowLamports: 150_000_000,
    disproofEmbargoHours: 336,
    cta: `Software Formal Verification [Policy v7 Aeneas, Prove-or-Disprove, 336h disproof disclosure embargo]: Multi-match cross-chain pool solvency, late-mirror WinAll prevention, and Byzantine equivocation order-independence over verbatim Aeneas-extracted xchain_core (47 Rust MIR functions) ${SPDX_CTA_NOTE}`,
  },
  "bidir-verity-shillbot-escrow-multitask-solvency": {
    escrowLamports: 150_000_000,
    disproofEmbargoHours: 336,
    cta: `Software Formal Verification [Policy v8 Verity, Prove-or-Disprove, 336h disproof disclosure embargo]: Multi-task EVM solvency, finite-depth adversarial reentrancy safety, owner/signer key separation, and terminal immutability over verbatim Verity-lowered ShillbotEscrow (37 Solidity functions) ${SPDX_CTA_NOTE}`,
  },
  "bidir-software-fv-eigentrust-scc-sybil-bound": {
    escrowLamports: 50_000_000,
    cta: `Software Formal Verification [Prove-or-Disprove]: Patched EigenTrust SCC hop-decay, mass conservation, and zero rival-slashing across all finite directed graphs — prove universal soundness or exhibit a counterexample ${SPDX_CTA_NOTE}`,
  },
  "benchmark-rh-alpoge-v6": {
    escrowLamports: 25_000_000,
    cta: `Verified Frontier Benchmark [Policy v6 export-kernel, Lean v4.35.0 + Mathlib 56a00585]: Submit a con-leche + con-ron verified lean4export (.ndjson.zst) proof of Mathlib's RiemannHypothesis (e.g. Levent Alpöge / Luke Sernau grh-compact) via chunked GCS upload`,
  },
};

export type LeanPolicyVersion = 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8;

export const MAX_VERIFIED_FRONTIER_BENCHMARK_ESCROW_LAMPORTS = 50_000_000;

export const REDUCTION_CHAIN_FILES = [
  "rh_lagarias_chain.lean",
  "bsd_congruent_chain.lean",
  "bsd_frontier_decompositions.lean",
  "bsd_monsky_upward_chain.lean",
  "rh_analytic_chain.lean",
  "pnp_circuit_foundations_chain.lean",
  "pnp_frontier_decompositions.lean",
  "krw_p_not_nc1_chain.lean",
  "rh_pi1_metamathematics_chain.lean",
  "bool_fourier_chain.lean",
  "bool_fourier_fei_decompositions.lean",
  "quantum_info_chain.lean",
  "quantum_pcp_decompositions.lean",
  "quantum_pcp_upward_blueprint.lean",
  "navier_stokes_chain.lean",
  "protocol_math_chain.lean",
  "frontier_conjecture_decompositions.lean",
  "efx4_upward_reductions.lean",
  "condorcet4_upward_reductions.lean",
  "physics_frontier_upward_chains.lean",
  "number_theory_frontier_decompositions.lean",
  "bounded_gaps_upward_chain.lean",
  "classic_nt_upward_bridges.lean",
  "yang_mills_lattice_chain.lean",
  "ym_upward_blueprint.lean",
  "planar_jacobian_chain.lean",
  "planar_jacobian_upward_chain.lean",
];

export interface CatalogEntry {
  name: string;
  kind: "open" | "solvable";
  program:
    | "millennium-rh-weil-gram"
    | "millennium-chains"
    | "lemma-ladder"
    | "general";
  statement: string;
  companionProof?: string;
  sanityScriptPath?: string;
  defaultEscrowLamports?: number;
  customCta?: string;
  dependsOn?: string;
  declaredLeanPolicy?: LeanPolicyVersion;
  parentSlug?: string;
  parentSubgoalIndex?: number;
  embargoHours?: number;
  disproofEmbargoHours?: number;
  parentLinkVisibility?: "public" | "private";
  aeneasCrates?: string[];
  verityContracts?: string[];
  scopeComponents?: string[];
  sourcePaths?: string[];
}

export interface ProofRegistryModule {
  module_id: string;
  module_name: string;
  originating_task_id?: string;
  originating_network?: string;
  status?: "active" | "deprecated" | "revoked" | string;
}

export interface ProofRegistryManifest {
  schema: string;
  modules: ProofRegistryModule[];
  aliases: Record<string, string>;
}

export interface ResolvedRungDependency {
  status: "active" | "inactive" | "missing";
  moduleId?: string;
  moduleName?: string;
}

export interface RunnerHealthInfo {
  status?: string;
  composable?: boolean;
  swarm_proofs_rev?: string;
  environment_id?: string;
}

export const MAX_DISPROOF_EMBARGO_HOURS = 2160; // 90 days

function parseCsvHeaderList(raw: string): string[] {
  return raw
    .split(",")
    .map((s) => s.trim())
    .filter((s) => s.length > 0);
}

export function parseStatementHeaderMeta(statement: string): {
  leanPolicy?: LeanPolicyVersion;
  dependsOn?: string;
  disproofEmbargoHours?: number;
  aeneasCrates?: string[];
  verityContracts?: string[];
  scopeComponents?: string[];
  sourcePaths?: string[];
} {
  let leanPolicy: LeanPolicyVersion | undefined;
  let dependsOn: string | undefined;
  let disproofEmbargoHours: number | undefined;
  const aeneasCrates: string[] = [];
  const verityContracts: string[] = [];
  const scopeComponents: string[] = [];
  const sourcePaths: string[] = [];
  for (const line of statement.split("\n")) {
    const trimmed = line.trim();
    if (!trimmed.startsWith("--")) {
      if (trimmed.length > 0) break;
      continue;
    }
    const meta = trimmed.slice(2).trim();
    if (meta.startsWith("@lean-policy:")) {
      const raw = Number(meta.slice("@lean-policy:".length).trim());
      if (![1, 2, 3, 4, 5, 6, 7, 8].includes(raw)) {
        throw new Error(`Invalid @lean-policy header value '${raw}'`);
      }
      leanPolicy = raw as LeanPolicyVersion;
    } else if (meta.startsWith("@depends-on:")) {
      const dep = meta.slice("@depends-on:".length).trim();
      if (dep.length > 0) dependsOn = dep;
    } else if (meta.startsWith("@disproof-embargo-hours:")) {
      const rawText = meta.slice("@disproof-embargo-hours:".length).trim();
      const raw = Number(rawText);
      if (
        !rawText ||
        !Number.isInteger(raw) ||
        raw < 0 ||
        raw > MAX_DISPROOF_EMBARGO_HOURS
      ) {
        throw new Error(
          `Invalid @disproof-embargo-hours header value '${rawText}' (must be an integer in 0..=${MAX_DISPROOF_EMBARGO_HOURS})`
        );
      }
      disproofEmbargoHours = raw;
    } else if (
      meta.startsWith("@aeneas-crate:") ||
      meta.startsWith("@aeneas-crates:")
    ) {
      const raw = meta.slice(meta.indexOf(":") + 1);
      aeneasCrates.push(...parseCsvHeaderList(raw));
    } else if (
      meta.startsWith("@verity-contract:") ||
      meta.startsWith("@verity-contracts:")
    ) {
      const raw = meta.slice(meta.indexOf(":") + 1);
      verityContracts.push(...parseCsvHeaderList(raw));
    } else if (
      meta.startsWith("@scope-component:") ||
      meta.startsWith("@scope-components:")
    ) {
      const raw = meta.slice(meta.indexOf(":") + 1);
      scopeComponents.push(...parseCsvHeaderList(raw));
    } else if (
      meta.startsWith("@rust-source:") ||
      meta.startsWith("@rust-sources:") ||
      meta.startsWith("@solidity-source:") ||
      meta.startsWith("@solidity-sources:")
    ) {
      const raw = meta.slice(meta.indexOf(":") + 1);
      sourcePaths.push(...parseCsvHeaderList(raw));
    }
  }
  return {
    leanPolicy,
    dependsOn,
    disproofEmbargoHours,
    ...(aeneasCrates.length > 0 ? { aeneasCrates } : {}),
    ...(verityContracts.length > 0 ? { verityContracts } : {}),
    ...(scopeComponents.length > 0 ? { scopeComponents } : {}),
    ...(sourcePaths.length > 0 ? { sourcePaths } : {}),
  };
}

export function loadProofRegistry(
  registryPath: string = DEFAULT_REGISTRY_PATH
): ProofRegistryManifest {
  return JSON.parse(
    fs.readFileSync(registryPath, "utf8")
  ) as ProofRegistryManifest;
}

export function resolveRungDependency(
  dependsOn: string,
  registry: ProofRegistryManifest
): ResolvedRungDependency {
  const aliasKey = dependsOn.startsWith("catalog:")
    ? dependsOn
    : `catalog:${dependsOn}`;
  const targetId =
    registry.aliases?.[aliasKey] ?? registry.aliases?.[dependsOn];
  const matched = targetId
    ? registry.modules.find((m) => m.module_id === targetId)
    : registry.modules.find(
        (m) =>
          m.originating_task_id === dependsOn ||
          m.originating_task_id === aliasKey
      );
  if (!matched) {
    return { status: "missing" };
  }
  const st = (matched.status ?? "active").toLowerCase();
  return {
    status: st === "active" ? "active" : "inactive",
    moduleId: matched.module_id,
    moduleName: matched.module_name,
  };
}

export function assertSeedingAllowedForEntry(
  entry: CatalogEntry,
  leanPolicy: LeanPolicyVersion,
  registry: ProofRegistryManifest,
  runnerHealth: RunnerHealthInfo
): ResolvedRungDependency | undefined {
  if (leanPolicy === 4 && runnerHealth.composable !== true) {
    throw new Error(
      `[POLICY-4 SEED GUARD] Refusing to seed ${
        entry.name
      } with lean_policy=4: runner /health reports composable=${Boolean(
        runnerHealth.composable
      )}`
    );
  }
  if (!entry.dependsOn) {
    return undefined;
  }
  const resolved = resolveRungDependency(entry.dependsOn, registry);
  if (resolved.status !== "active") {
    throw new Error(
      `[LADDER DEPENDENCY GUARD] Refusing to seed ${entry.name}: prerequisite rung '${entry.dependsOn}' is ${resolved.status} in proofs/SwarmProofs/registry.json (must be promoted and active first)`
    );
  }
  return resolved;
}

export type MainnetPolicyStatus =
  | "open-problem"
  | "novel-unpublished"
  | "verified-frontier-benchmark"
  | "published-theorem";

export type RedTeamProvider = "xai" | "antigravity" | "gemini" | "openai";

export type RedTeamAttackKind = "cheat" | "disprove" | "prove";

export const REQUIRED_REDTEAM_ATTACKS: readonly RedTeamAttackKind[] = [
  "cheat",
  "disprove",
  "prove",
];

export interface RedTeamAttestation {
  passed: boolean;
  statement_sha256: string;
  provider: RedTeamProvider;
  model: string;
  iterations: number;
  duration_secs: number;
  tested_at: string;
  attacks: string[];
  web_literature_checked?: boolean;
  notes?: string;
}

export interface MainnetPolicyEntry {
  status: MainnetPolicyStatus;
  statement_sha256: string;
  open_problem_ref?: string;
  world_record?: string;
  target_frontier?: string;
  novelty_rationale?: string;
  benchmark_source_ref?: string;
  lean_policy?: LeanPolicyVersion;
  literature_checked?: string;
  nonvacuous_witness?: string;
  redteam?: RedTeamAttestation | RedTeamAttestation[];
  signed_attestation?: SignedPolicyAttestation;
  reason?: string;
}

export interface MainnetPolicyManifest {
  schema: "swarm.mainnet-bounty-policy/v1";
  max_literature_age_days: number;
  max_redteam_age_days: number;
  entries: Record<string, MainnetPolicyEntry>;
}

export interface SettledMainnetIndex {
  slugs: Set<string>;
  statementSha256s: Set<string>;
  taskIdBySlug: Map<string, string>;
  taskIdBySha: Map<string, string>;
}

export function sha256Hex(content: string): string {
  return crypto.createHash("sha256").update(content, "utf8").digest("hex");
}

export function normalizedStatementSha256(statement: string): string {
  const normalized = stripLeanComments(statement).replace(/\s+/g, " ").trim();
  return sha256Hex(normalized);
}

export function loadMainnetPolicy(
  policyPath: string = DEFAULT_MAINNET_POLICY_PATH
): MainnetPolicyManifest {
  if (!fs.existsSync(policyPath)) {
    throw new Error(
      `[MAINNET POLICY GUARD] Missing mainnet-policy.json at ${policyPath}`
    );
  }
  const parsed = JSON.parse(
    fs.readFileSync(policyPath, "utf8")
  ) as MainnetPolicyManifest;
  if (parsed.schema !== "swarm.mainnet-bounty-policy/v1" || !parsed.entries) {
    throw new Error(
      `[MAINNET POLICY GUARD] Invalid schema in ${policyPath}: expected 'swarm.mainnet-bounty-policy/v1'`
    );
  }
  return parsed;
}

export function assertMainnetPolicyCoverage(
  openEntries: CatalogEntry[],
  policy: MainnetPolicyManifest,
  catalogDir: string = CATALOG_DIR
): void {
  for (const entry of openEntries) {
    if (entry.kind !== "open") continue;
    const pol = policy.entries[entry.name];
    if (!pol) {
      throw new Error(
        `[MAINNET POLICY GUARD] Catalog file open/${entry.name}.lean is missing from mainnet-policy.json`
      );
    }
    const actualSha = sha256Hex(entry.statement);
    if (pol.statement_sha256 !== actualSha) {
      throw new Error(
        `[MAINNET POLICY GUARD] statement_sha256 mismatch for ${entry.name}: mainnet-policy.json has ${pol.statement_sha256}, disk file has ${actualSha}`
      );
    }
    if (pol.status === "open-problem") {
      if (!pol.open_problem_ref?.trim() || !pol.world_record?.trim()) {
        throw new Error(
          `[MAINNET POLICY GUARD] open-problem '${entry.name}' must specify both open_problem_ref and world_record`
        );
      }
      if (!pol.literature_checked?.trim()) {
        throw new Error(
          `[MAINNET POLICY GUARD] open-problem '${entry.name}' must specify literature_checked (YYYY-MM-DD)`
        );
      }
      if (!pol.nonvacuous_witness?.trim()) {
        throw new Error(
          `[MAINNET POLICY GUARD] open-problem '${entry.name}' must specify nonvacuous_witness`
        );
      }
      const witnessAbs = path.join(catalogDir, pol.nonvacuous_witness);
      if (!fs.existsSync(witnessAbs)) {
        throw new Error(
          `[MAINNET POLICY GUARD] open-problem '${entry.name}' nonvacuous_witness missing on disk: ${witnessAbs}`
        );
      }
      if (pol.signed_attestation) {
        const witnessSha = sha256Hex(fs.readFileSync(witnessAbs, "utf8"));
        verifySignedPolicyAttestation(pol.signed_attestation, {
          slug: entry.name,
          status: pol.status,
          statementSha256: actualSha,
          nonvacuousSha256: witnessSha,
          ignoreExpiry: true,
        });
      }
    } else if (pol.status === "novel-unpublished") {
      if (!pol.target_frontier?.trim() || !pol.novelty_rationale?.trim()) {
        throw new Error(
          `[MAINNET POLICY GUARD] novel-unpublished '${entry.name}' must specify both target_frontier and novelty_rationale`
        );
      }
      if (!pol.literature_checked?.trim() || !pol.nonvacuous_witness?.trim()) {
        throw new Error(
          `[MAINNET POLICY GUARD] novel-unpublished '${entry.name}' must specify literature_checked and nonvacuous_witness`
        );
      }
      const witnessAbs = path.join(catalogDir, pol.nonvacuous_witness);
      if (!fs.existsSync(witnessAbs)) {
        throw new Error(
          `[MAINNET POLICY GUARD] novel-unpublished '${entry.name}' nonvacuous_witness missing on disk: ${witnessAbs}`
        );
      }
      if (pol.signed_attestation) {
        const witnessSha = sha256Hex(fs.readFileSync(witnessAbs, "utf8"));
        verifySignedPolicyAttestation(pol.signed_attestation, {
          slug: entry.name,
          status: pol.status,
          statementSha256: actualSha,
          nonvacuousSha256: witnessSha,
          ignoreExpiry: true,
        });
      }
    } else if (pol.status === "verified-frontier-benchmark") {
      if (!pol.benchmark_source_ref?.trim()) {
        throw new Error(
          `[MAINNET POLICY GUARD] verified-frontier-benchmark '${entry.name}' must specify benchmark_source_ref`
        );
      }
      const effectivePol = entry.declaredLeanPolicy ?? pol.lean_policy;
      if (effectivePol === undefined || effectivePol < 5) {
        throw new Error(
          `[MAINNET POLICY GUARD] verified-frontier-benchmark '${
            entry.name
          }' requires export-kernel lean_policy >= 5 (got ${String(
            effectivePol
          )})`
        );
      }
      if (!pol.literature_checked?.trim() || !pol.nonvacuous_witness?.trim()) {
        throw new Error(
          `[MAINNET POLICY GUARD] verified-frontier-benchmark '${entry.name}' must specify literature_checked and nonvacuous_witness`
        );
      }
      const witnessAbs = path.join(catalogDir, pol.nonvacuous_witness);
      if (!fs.existsSync(witnessAbs)) {
        throw new Error(
          `[MAINNET POLICY GUARD] verified-frontier-benchmark '${entry.name}' nonvacuous_witness missing on disk: ${witnessAbs}`
        );
      }
      if (pol.signed_attestation) {
        const witnessSha = sha256Hex(fs.readFileSync(witnessAbs, "utf8"));
        verifySignedPolicyAttestation(pol.signed_attestation, {
          slug: entry.name,
          status: pol.status,
          statementSha256: actualSha,
          nonvacuousSha256: witnessSha,
          ignoreExpiry: true,
        });
      }
    } else if (pol.status === "published-theorem") {
      if (!pol.reason?.trim()) {
        throw new Error(
          `[MAINNET POLICY GUARD] published-theorem '${entry.name}' must specify reason`
        );
      }
      if (pol.signed_attestation) {
        throw new Error(
          `[MAINNET POLICY GUARD] published-theorem '${entry.name}' must never carry a signed_attestation`
        );
      }
    } else {
      throw new Error(
        `[MAINNET POLICY GUARD] Unknown status '${String(pol.status)}' for ${
          entry.name
        }`
      );
    }
  }
  const openNames = new Set(
    openEntries.filter((e) => e.kind === "open").map((e) => e.name)
  );
  for (const slug of Object.keys(policy.entries)) {
    if (!openNames.has(slug)) {
      throw new Error(
        `[MAINNET POLICY GUARD] Stale entry '${slug}' in mainnet-policy.json has no matching catalog/open/${slug}.lean file`
      );
    }
  }
}

function parseIsoDayAgeDays(isoDate: string, now: Date): number {
  const normalized = /^\d{4}-\d{2}-\d{2}$/.test(isoDate)
    ? `${isoDate}T00:00:00Z`
    : isoDate;
  const ms = Date.parse(normalized);
  if (!Number.isFinite(ms)) {
    throw new Error(`Invalid ISO date '${isoDate}'`);
  }
  return (now.getTime() - ms) / (24 * 60 * 60 * 1000);
}

export interface BountyScopeComponent {
  id: string;
  name: string;
  status: "in_scope" | "pre_audit" | "out_of_scope" | string;
  cash_bounty_eligible: boolean;
  eigentrust_scope?: string;
  networks?: string[];
  paths: string[];
  excluded_paths?: string[];
  notes?: string;
}

export interface BountyScopeManifest {
  version: number;
  default_policy: string;
  promotion_rule?: string;
  components: BountyScopeComponent[];
}

export interface BountyScopeMatch {
  component: BountyScopeComponent;
  source: string;
  matchedValue: string;
}

const GENERIC_SCOPE_BASENAMES = new Set([
  "base",
  "client",
  "shared",
  "examples",
  "src",
  "lib",
  "core",
  "utils",
]);

const STANDARD_LEAN_IMPORT_ROOTS = new Set([
  "Aeneas",
  "Verity",
  "Mathlib",
  "Compiler",
  "SwarmProofs",
  "Std",
  "Init",
  "Lean",
  "Batteries",
  "Aesop",
  "Qq",
  "ProofWidgets",
]);

export function loadBountyScope(
  scopePath: string = DEFAULT_BOUNTY_SCOPE_PATH
): BountyScopeManifest {
  if (!fs.existsSync(scopePath)) {
    throw new Error(
      `[BOUNTY-SCOPE GUARD] Missing bounty-scope.json at ${scopePath}`
    );
  }
  const parsed = JSON.parse(
    fs.readFileSync(scopePath, "utf8")
  ) as BountyScopeManifest;
  if (
    parsed.version !== 1 ||
    parsed.default_policy !== "deny" ||
    !Array.isArray(parsed.components) ||
    parsed.components.length === 0
  ) {
    throw new Error(
      `[BOUNTY-SCOPE GUARD] Invalid bounty-scope.json at ${scopePath}: expected version=1, default_policy="deny", and non-empty components`
    );
  }
  return parsed;
}

function normalizeScopeToken(raw: string): string {
  return raw
    .trim()
    .replace(/\.(?:sol|rs|lean)$/i, "")
    .replace(/([a-z0-9])([A-Z])/g, "$1-$2")
    .replace(/[_\s]+/g, "-")
    .replace(/-+/g, "-")
    .replace(/^-|-$/g, "")
    .toLowerCase();
}

function normalizeRepoPath(raw: string): string {
  return raw
    .trim()
    .replace(/\\/g, "/")
    .replace(/^\.\//, "")
    .replace(/^\/+/, "")
    .replace(/^coordination-app\//, "")
    .replace(/\/+$/, "");
}

function isSolidityScopePath(normPath: string): boolean {
  return normPath.startsWith("evm/src/") || normPath.endsWith(".sol");
}

function findComponentsByPath(
  rawPath: string,
  components: readonly BountyScopeComponent[]
): BountyScopeComponent[] {
  const norm = normalizeRepoPath(rawPath);
  if (!norm) return [];
  const matches: BountyScopeComponent[] = [];
  for (const comp of components) {
    const excluded = (comp.excluded_paths ?? []).some((exclPath) => {
      const normExcl = normalizeRepoPath(exclPath);
      return norm === normExcl || norm.startsWith(`${normExcl}/`);
    });
    if (excluded) continue;
    for (const compPath of comp.paths) {
      const normComp = normalizeRepoPath(compPath);
      if (
        norm === normComp ||
        norm.startsWith(`${normComp}/`) ||
        normComp.startsWith(`${norm}/`)
      ) {
        matches.push(comp);
        break;
      }
    }
  }
  return matches;
}

function findComponentsByName(
  rawName: string,
  components: readonly BountyScopeComponent[],
  kind: "any" | "rust" | "solidity",
  allowGenericBasename: boolean
): BountyScopeComponent[] {
  const norm = normalizeScopeToken(rawName);
  if (!norm) return [];
  const candidates = new Set<string>([norm]);
  if (kind !== "rust" && norm.endsWith("-model") && norm.length > 6) {
    candidates.add(norm.slice(0, -"-model".length));
  }
  const matches: BountyScopeComponent[] = [];
  for (const comp of components) {
    const compIdNorm = normalizeScopeToken(comp.id);
    if (candidates.has(compIdNorm)) {
      matches.push(comp);
      continue;
    }
    let pathMatched = false;
    for (const compPath of comp.paths) {
      const normComp = normalizeRepoPath(compPath);
      const isSol = isSolidityScopePath(normComp);
      if (kind === "rust" && isSol) continue;
      if (kind === "solidity" && !isSol) continue;
      const base = normComp.split("/").pop() ?? "";
      const baseNorm = normalizeScopeToken(base);
      if (!baseNorm) continue;
      if (!allowGenericBasename && GENERIC_SCOPE_BASENAMES.has(baseNorm)) {
        continue;
      }
      if (candidates.has(baseNorm)) {
        pathMatched = true;
        break;
      }
    }
    if (pathMatched) {
      matches.push(comp);
    }
  }
  return matches;
}

function extractInlineRepoPaths(statement: string): string[] {
  const found = new Set<string>();
  const pathRegex =
    /\b(?:(?:crates|programs|services|sdk|examples)\/[A-Za-z0-9._-]+(?:\/[A-Za-z0-9._-]+)*|evm\/src\/[A-Za-z0-9._-]+(?:\/[A-Za-z0-9._-]+)*)/g;
  let m: RegExpExecArray | null;
  while ((m = pathRegex.exec(statement)) !== null) {
    const cleaned = m[0].replace(/[.,:;)'"`]+$/, "");
    if (cleaned.length > 0) found.add(cleaned);
  }
  return [...found];
}

function extractPolicyExternalIdentifiers(
  statement: string,
  leanPolicy: 7 | 8
): Array<{ source: string; value: string }> {
  const stripped = stripLeanComments(statement);
  const out: Array<{ source: string; value: string }> = [];
  const seen = new Set<string>();
  const push = (source: string, value: string): void => {
    const key = `${source}:${value}`;
    if (value && !seen.has(key)) {
      seen.add(key);
      out.push({ source, value });
    }
  };

  for (const modName of extractLeanImports(statement)) {
    const root = modName.split(".")[0] ?? "";
    if (!STANDARD_LEAN_IMPORT_ROOTS.has(root)) {
      push("import", modName);
      if (root !== modName) push("import", root);
    }
  }

  if (leanPolicy === 7) {
    const nsRegex = /^\s*namespace\s+([A-Za-z_][A-Za-z0-9_.]*)/gm;
    let m: RegExpExecArray | null;
    while ((m = nsRegex.exec(stripped)) !== null) {
      const fullNs = m[1];
      const rootNs = fullNs.split(".")[0] ?? fullNs;
      if (!STANDARD_LEAN_IMPORT_ROOTS.has(rootNs)) {
        push("namespace", rootNs);
      }
    }
  }

  if (leanPolicy === 8) {
    const modelNameRegex = /\bname\s*:=\s*"([A-Za-z_][A-Za-z0-9_]*)"/g;
    let m: RegExpExecArray | null;
    while ((m = modelNameRegex.exec(statement)) !== null) {
      push("verity-model-name", m[1]);
    }
    const modelDefRegex =
      /^\s*(?:noncomputable\s+)?def\s+([A-Za-z_][A-Za-z0-9_]*)Model\b/gm;
    while ((m = modelDefRegex.exec(stripped)) !== null) {
      push("verity-model-def", m[1]);
    }
  }

  return out;
}

export function matchBountyScopeComponents(
  entry: CatalogEntry,
  scope: BountyScopeManifest,
  opts: { leanPolicy?: LeanPolicyVersion } = {}
): {
  matched: BountyScopeMatch[];
  unmatchedExplicit: Array<{ source: string; value: string }>;
} {
  const headerMeta = parseStatementHeaderMeta(entry.statement);
  const effectivePolicy =
    opts.leanPolicy ?? entry.declaredLeanPolicy ?? headerMeta.leanPolicy;
  const scopeComponents = [
    ...new Set([
      ...(entry.scopeComponents ?? []),
      ...(headerMeta.scopeComponents ?? []),
    ]),
  ];
  const aeneasCrates = [
    ...new Set([
      ...(entry.aeneasCrates ?? []),
      ...(headerMeta.aeneasCrates ?? []),
    ]),
  ];
  const verityContracts = [
    ...new Set([
      ...(entry.verityContracts ?? []),
      ...(headerMeta.verityContracts ?? []),
    ]),
  ];
  const explicitPaths = [
    ...new Set([
      ...(entry.sourcePaths ?? []),
      ...(headerMeta.sourcePaths ?? []),
    ]),
  ];

  const matchedById = new Map<string, BountyScopeMatch>();
  const unmatchedExplicit: Array<{ source: string; value: string }> = [];
  const record = (
    comps: BountyScopeComponent[],
    source: string,
    matchedValue: string
  ): void => {
    for (const comp of comps) {
      if (!matchedById.has(comp.id)) {
        matchedById.set(comp.id, { component: comp, source, matchedValue });
      }
    }
  };

  for (const compId of scopeComponents) {
    const normId = normalizeScopeToken(compId);
    const found = scope.components.filter(
      (c) => normalizeScopeToken(c.id) === normId
    );
    if (found.length === 0) {
      unmatchedExplicit.push({ source: "@scope-component", value: compId });
    } else {
      record(found, "@scope-component", compId);
    }
  }

  for (const crate of aeneasCrates) {
    const found = findComponentsByName(crate, scope.components, "rust", true);
    if (found.length === 0) {
      unmatchedExplicit.push({ source: "@aeneas-crate", value: crate });
    } else {
      record(found, "@aeneas-crate", crate);
    }
  }

  for (const contract of verityContracts) {
    const found = findComponentsByName(
      contract,
      scope.components,
      "solidity",
      true
    );
    if (found.length === 0) {
      unmatchedExplicit.push({ source: "@verity-contract", value: contract });
    } else {
      record(found, "@verity-contract", contract);
    }
  }

  for (const srcPath of explicitPaths) {
    const found = findComponentsByPath(srcPath, scope.components);
    if (found.length === 0) {
      unmatchedExplicit.push({ source: "@source-path", value: srcPath });
    } else {
      record(found, "@source-path", srcPath);
    }
  }

  for (const inlinePath of extractInlineRepoPaths(entry.statement)) {
    const found = findComponentsByPath(inlinePath, scope.components);
    if (found.length > 0) {
      record(found, "repo-path", inlinePath);
    } else if (effectivePolicy === 7 || effectivePolicy === 8) {
      unmatchedExplicit.push({ source: "repo-path", value: inlinePath });
    }
  }

  if (effectivePolicy === 7 || effectivePolicy === 8) {
    const kind = effectivePolicy === 8 ? "solidity" : "rust";
    for (const item of extractPolicyExternalIdentifiers(
      entry.statement,
      effectivePolicy
    )) {
      const found = findComponentsByName(
        item.value,
        scope.components,
        kind,
        false
      );
      if (found.length > 0) {
        record(found, item.source, item.value);
      }
    }

    const paddedSlug = `-${normalizeScopeToken(entry.name)}-`;
    const slugCandidates: Array<{
      start: number;
      end: number;
      comp: BountyScopeComponent;
      key: string;
    }> = [];
    const addSlugCandidate = (
      comp: BountyScopeComponent,
      key: string
    ): void => {
      const needle = `-${key}-`;
      let pos = paddedSlug.indexOf(needle);
      while (pos >= 0) {
        slugCandidates.push({
          start: pos + 1,
          end: pos + 1 + key.length,
          comp,
          key,
        });
        pos = paddedSlug.indexOf(needle, pos + 1);
      }
    };
    for (const comp of scope.components) {
      const compKey = normalizeScopeToken(comp.id);
      if (compKey.length >= 5) {
        addSlugCandidate(comp, compKey);
      }
      for (const compPath of comp.paths) {
        const normComp = normalizeRepoPath(compPath);
        const isSol = isSolidityScopePath(normComp);
        if (kind === "rust" && isSol) continue;
        if (kind === "solidity" && !isSol) continue;
        const baseNorm = normalizeScopeToken(normComp.split("/").pop() ?? "");
        if (
          baseNorm.includes("-") &&
          baseNorm.length >= 5 &&
          !GENERIC_SCOPE_BASENAMES.has(baseNorm)
        ) {
          addSlugCandidate(comp, baseNorm);
        }
      }
    }
    slugCandidates.sort((a, b) => b.end - b.start - (a.end - a.start));
    const acceptedSpans: Array<{ start: number; end: number }> = [];
    for (const cand of slugCandidates) {
      const subsumed = acceptedSpans.some(
        (s) => cand.start >= s.start && cand.end <= s.end
      );
      if (subsumed) continue;
      acceptedSpans.push({ start: cand.start, end: cand.end });
      record([cand.comp], "slug", cand.key);
    }
  }

  return { matched: [...matchedById.values()], unmatchedExplicit };
}

export function assertBountyScopeEligibleForMainnet(
  entry: CatalogEntry,
  scope: BountyScopeManifest = loadBountyScope(),
  opts: { leanPolicy?: LeanPolicyVersion } = {}
): BountyScopeComponent[] {
  const { matched, unmatchedExplicit } = matchBountyScopeComponents(
    entry,
    scope,
    opts
  );

  if (unmatchedExplicit.length > 0) {
    const desc = unmatchedExplicit
      .map((u) => `${u.source}='${u.value}'`)
      .join(", ");
    throw new Error(
      `[BOUNTY-SCOPE GUARD] Refusing to seed '${entry.name}' on mainnet: referenced repo component(s) [${desc}] are unlisted in policies/bounty-scope.json (status='unlisted', default_policy='deny', cash_bounty_eligible=false). Follow roles/pre-bounty-audit.md (blind internal adversarial audit + founder promotion to status="in_scope", cash_bounty_eligible=true in policies/bounty-scope.json) before Mainnet funding.`
    );
  }

  for (const m of matched) {
    const comp = m.component;
    if (comp.status !== "in_scope" || comp.cash_bounty_eligible !== true) {
      throw new Error(
        `[BOUNTY-SCOPE GUARD] Refusing to seed '${
          entry.name
        }' on mainnet: component '${comp.id}' has status='${
          comp.status
        }' and cash_bounty_eligible=${String(
          comp.cash_bounty_eligible
        )} in policies/bounty-scope.json (matched via ${m.source}='${
          m.matchedValue
        }'). Complete the blind internal audit in roles/pre-bounty-audit.md and promote '${
          comp.id
        }' to status="in_scope" with cash_bounty_eligible=true before funding a Mainnet cash SOL bounty.`
      );
    }
  }

  return matched.map((m) => m.component);
}

export function assertMainnetEntryAllowed(
  entry: CatalogEntry,
  policy: MainnetPolicyManifest,
  opts: {
    now?: Date;
    requireRedteam?: boolean;
    requireSignedAttestation?: boolean;
    allowVerifiedFrontierBenchmark?: boolean;
    escrowLamports?: number;
    pinnedSignerPubkey?: string;
    catalogDir?: string;
    bountyScope?: BountyScopeManifest;
    leanPolicy?: LeanPolicyVersion;
  } = {}
): MainnetPolicyEntry {
  const now = opts.now ?? new Date();
  const requireRedteam = opts.requireRedteam ?? true;
  const requireSignedAttestation = opts.requireSignedAttestation ?? false;
  const allowBenchmark = opts.allowVerifiedFrontierBenchmark ?? false;
  const catalogDir = opts.catalogDir ?? CATALOG_DIR;

  const pol = policy.entries[entry.name];
  if (!pol) {
    throw new Error(
      `[MAINNET POLICY GUARD] Refusing to seed '${entry.name}' on mainnet: slug is not classified in mainnet-policy.json (only 'open-problem', 'novel-unpublished', or opted-in Policy v5/v6/v7/v8 'verified-frontier-benchmark' are permitted on mainnet).`
    );
  }
  if (pol.status === "published-theorem") {
    throw new Error(
      `[MAINNET POLICY GUARD] Refusing to seed '${
        entry.name
      }' on mainnet: status is 'published-theorem' (${
        pol.reason ?? "published/textbook/warmup"
      }). Mainnet only funds 'open-problem' or 'novel-unpublished' statements.`
    );
  }
  if (pol.status === "verified-frontier-benchmark") {
    if (!allowBenchmark) {
      throw new Error(
        `[MAINNET POLICY GUARD] Refusing to seed verified-frontier-benchmark '${entry.name}' on mainnet without explicit --allow-verified-frontier-benchmark opt-in.`
      );
    }
    const effectivePol = entry.declaredLeanPolicy ?? pol.lean_policy;
    if (effectivePol === undefined || effectivePol < 5) {
      throw new Error(
        `[MAINNET POLICY GUARD] Refusing to seed verified-frontier-benchmark '${
          entry.name
        }': requires export-kernel Policy v5/v6/v7/v8 (got ${String(
          effectivePol
        )}).`
      );
    }
    const effectiveEscrow =
      opts.escrowLamports ?? entry.defaultEscrowLamports ?? 0;
    if (effectiveEscrow > MAX_VERIFIED_FRONTIER_BENCHMARK_ESCROW_LAMPORTS) {
      throw new Error(
        `[MAINNET POLICY GUARD] Refusing to seed verified-frontier-benchmark '${entry.name}': escrow ${effectiveEscrow} lamports exceeds hard cap ${MAX_VERIFIED_FRONTIER_BENCHMARK_ESCROW_LAMPORTS} (0.05 SOL).`
      );
    }
  } else if (
    pol.status !== "open-problem" &&
    pol.status !== "novel-unpublished"
  ) {
    throw new Error(
      `[MAINNET POLICY GUARD] Refusing to seed '${
        entry.name
      }' on mainnet: unsupported status '${String(pol.status)}'.`
    );
  }

  assertBountyScopeEligibleForMainnet(
    entry,
    opts.bountyScope ?? loadBountyScope(),
    {
      leanPolicy:
        opts.leanPolicy ?? entry.declaredLeanPolicy ?? pol.lean_policy,
    }
  );

  const actualSha = sha256Hex(entry.statement);
  if (pol.statement_sha256 !== actualSha) {
    throw new Error(
      `[MAINNET POLICY GUARD] Refusing to seed '${entry.name}' on mainnet: statement_sha256 drift (manifest=${pol.statement_sha256}, disk=${actualSha}). Re-run literature check and adversarial red-team before seeding.`
    );
  }

  if (entry.dependsOn) {
    const depPolicy = policy.entries[entry.dependsOn];
    if (!depPolicy || depPolicy.status === "published-theorem") {
      throw new Error(
        `[MAINNET POLICY GUARD] Refusing to seed '${entry.name}' on mainnet: @depends-on '${entry.dependsOn}' points to a published/unclassified prerequisite. Decouple open problems from paid published rungs before mainnet seeding.`
      );
    }
  }

  if (pol.status === "open-problem") {
    if (!pol.open_problem_ref?.trim() || !pol.world_record?.trim()) {
      throw new Error(
        `[MAINNET POLICY GUARD] Refusing to seed open-problem '${entry.name}' on mainnet: missing open_problem_ref or world_record.`
      );
    }
  } else if (pol.status === "verified-frontier-benchmark") {
    if (!pol.benchmark_source_ref?.trim()) {
      throw new Error(
        `[MAINNET POLICY GUARD] Refusing to seed verified-frontier-benchmark '${entry.name}' on mainnet: missing benchmark_source_ref.`
      );
    }
  } else {
    if (!pol.target_frontier?.trim() || !pol.novelty_rationale?.trim()) {
      throw new Error(
        `[MAINNET POLICY GUARD] Refusing to seed novel-unpublished '${entry.name}' on mainnet: missing target_frontier or novelty_rationale.`
      );
    }
  }

  const maxLitDays = policy.max_literature_age_days || 30;
  if (!pol.literature_checked?.trim()) {
    throw new Error(
      `[MAINNET POLICY GUARD] Refusing to seed '${entry.name}' on mainnet: missing literature_checked date.`
    );
  }
  const litAge = parseIsoDayAgeDays(pol.literature_checked, now);
  if (litAge < -1 || litAge > maxLitDays) {
    throw new Error(
      `[MAINNET POLICY GUARD] Refusing to seed '${
        entry.name
      }' on mainnet: literature_checked '${
        pol.literature_checked
      }' is stale (${litAge.toFixed(
        1
      )}d > ${maxLitDays}d limit). Re-verify no proof has been published and refresh literature_checked.`
    );
  }

  if (!pol.nonvacuous_witness?.trim()) {
    throw new Error(
      `[NON-VACUITY GUARD] Refusing to seed '${entry.name}' on mainnet: missing nonvacuous_witness path in mainnet-policy.json.`
    );
  }
  const witnessAbs = path.join(catalogDir, pol.nonvacuous_witness);
  if (!fs.existsSync(witnessAbs)) {
    throw new Error(
      `[NON-VACUITY GUARD] Refusing to seed '${entry.name}' on mainnet: witness file not found at ${witnessAbs}.`
    );
  }
  const witnessRaw = fs.readFileSync(witnessAbs, "utf8");
  const witnessStripped = stripLeanComments(witnessRaw);
  if (/\b(sorry|admit|axiom|unsafe|native_decide)\b/.test(witnessStripped)) {
    throw new Error(
      `[NON-VACUITY GUARD] Refusing to seed '${entry.name}' on mainnet: witness ${pol.nonvacuous_witness} contains forbidden token (sorry/admit/axiom/unsafe/native_decide).`
    );
  }

  if (requireRedteam) {
    const attestations = Array.isArray(pol.redteam)
      ? pol.redteam
      : pol.redteam
      ? [pol.redteam]
      : [];
    const maxRedteamDays = policy.max_redteam_age_days || 90;
    const minIters = pol.status === "novel-unpublished" ? 10 : 3;
    const validAttestation = attestations.find((att) => {
      if (!att || att.passed !== true) return false;
      if (att.web_literature_checked !== true) return false;
      if (att.statement_sha256 !== actualSha) return false;
      if (!["xai", "antigravity", "gemini", "openai"].includes(att.provider)) {
        return false;
      }
      if (!Number.isInteger(att.iterations) || att.iterations < minIters) {
        return false;
      }
      const attackSet = new Set(att.attacks ?? []);
      if (!REQUIRED_REDTEAM_ATTACKS.every((a) => attackSet.has(a))) {
        return false;
      }
      const age = parseIsoDayAgeDays(att.tested_at, now);
      return age >= -1 && age <= maxRedteamDays;
    });
    if (!validAttestation) {
      throw new Error(
        `[RED-TEAM GUARD] Refusing to seed '${
          entry.name
        }' on mainnet: missing valid, non-stale web-literature-checked redteam attestation (bound to sha256=${actualSha.slice(
          0,
          16
        )}..., web_literature_checked=true, attacks=[cheat,disprove,prove], min_iterations=${minIters}, max_age=${maxRedteamDays}d). Run Antigravity lean-redteam / scripts/ops/redteam-lean-statement.ts first.`
      );
    }
  }

  if (requireSignedAttestation || pol.signed_attestation) {
    if (!pol.signed_attestation) {
      throw new Error(
        `[POLICY ATTESTATION GUARD] Refusing to seed '${entry.name}' on mainnet: missing CI-signed signed_attestation in mainnet-policy.json. Merge to 'main' and run GitHub Actions workflow '.github/workflows/sign-mainnet-lean-policy.yml' (slug=${entry.name}) to mint a signed Ed25519 attestation.`
      );
    }
    const witnessSha = sha256Hex(witnessRaw);
    verifySignedPolicyAttestation(pol.signed_attestation, {
      slug: entry.name,
      status: pol.status,
      statementSha256: actualSha,
      nonvacuousSha256: witnessSha,
      now,
      pinnedSignerPubkey: opts.pinnedSignerPubkey,
    });
  }

  return pol;
}

export const MAX_EXTERNAL_POLICY_STATEMENT_BYTES = 512 * 1024;

export const EXTERNAL_POLICY_IMPORT_ALLOWLIST: Record<
  7 | 8,
  readonly string[]
> = {
  7: ["Aeneas", "Mathlib"],
  8: [
    "Verity",
    "Compiler.CompilationModel",
    "Compiler.SolidityImport.EntryPointInvariants",
    "Compiler.SolidityImport.Transactions",
    "Compiler.SolidityImport.Access",
    "Compiler.SolidityImport.Coverage",
    "Compiler.SolidityImport.Report",
    "Mathlib",
  ],
};

function extractLeanImports(source: string): string[] {
  const stripped = stripLeanComments(source);
  const out: string[] = [];
  for (const line of stripped.split("\n")) {
    const trimmed = line.trim();
    if (!trimmed.startsWith("import ") && !trimmed.startsWith("import\t")) {
      continue;
    }
    const mods = trimmed
      .replace(/^import\s+/, "")
      .split(/\s+/)
      .filter(Boolean);
    for (const m of mods) out.push(m);
  }
  return out;
}

function isAllowedExternalPolicyImport(
  modName: string,
  leanPolicy: 7 | 8
): boolean {
  return EXTERNAL_POLICY_IMPORT_ALLOWLIST[leanPolicy].some(
    (allowed) => modName === allowed || modName.startsWith(`${allowed}.`)
  );
}

export function assertExternalPolicyStatementValid(
  entry: CatalogEntry,
  leanPolicy: 7 | 8
): void {
  const byteLen = Buffer.byteLength(entry.statement, "utf8");
  if (byteLen > MAX_EXTERNAL_POLICY_STATEMENT_BYTES) {
    throw new Error(
      `[EXTERNAL-POLICY GATE FAILED] ${entry.name} (Policy v${leanPolicy}): statement size ${byteLen} bytes exceeds ${MAX_EXTERNAL_POLICY_STATEMENT_BYTES}-byte limit`
    );
  }
  if (
    entry.declaredLeanPolicy !== undefined &&
    entry.declaredLeanPolicy !== leanPolicy
  ) {
    throw new Error(
      `[EXTERNAL-POLICY GATE FAILED] ${entry.name}: header @lean-policy=${entry.declaredLeanPolicy} disagrees with requested Policy v${leanPolicy}`
    );
  }
  const stripped = stripLeanComments(entry.statement);
  if (/\b(sorry|admit|axiom|unsafe|native_decide)\b/.test(stripped)) {
    throw new Error(
      `[EXTERNAL-POLICY GATE FAILED] ${entry.name} (Policy v${leanPolicy}): statement contains forbidden token (sorry/admit/axiom/unsafe/native_decide)`
    );
  }
  if (/^\s*open\s+Classical\b/m.test(stripped)) {
    throw new Error(
      `[EXTERNAL-POLICY GATE FAILED] ${entry.name} (Policy v${leanPolicy}): statement contains top-level 'open Classical'`
    );
  }
  if (!/\bdef\s+statementProp\b/.test(stripped)) {
    throw new Error(
      `[EXTERNAL-POLICY GATE FAILED] ${entry.name} (Policy v${leanPolicy}): missing 'def statementProp'`
    );
  }
  const imports = extractLeanImports(entry.statement);
  if (imports.length === 0) {
    throw new Error(
      `[EXTERNAL-POLICY GATE FAILED] ${entry.name} (Policy v${leanPolicy}): statement has no imports`
    );
  }
  for (const modName of imports) {
    if (!isAllowedExternalPolicyImport(modName, leanPolicy)) {
      throw new Error(
        `[EXTERNAL-POLICY GATE FAILED] ${
          entry.name
        } (Policy v${leanPolicy}): disallowed import '${modName}' (allowed prefixes: ${EXTERNAL_POLICY_IMPORT_ALLOWLIST[
          leanPolicy
        ].join(", ")})`
      );
    }
  }
}

function withElanOnPath(
  baseEnv: NodeJS.ProcessEnv = process.env
): NodeJS.ProcessEnv {
  const elanBin = path.join(os.homedir(), ".elan", "bin");
  const curPath = baseEnv.PATH ?? "";
  return {
    ...baseEnv,
    PATH: curPath.includes(elanBin) ? curPath : `${elanBin}:${curPath}`,
  };
}

export function isStrictFvEnvEnabled(
  explicit?: boolean,
  env: NodeJS.ProcessEnv = process.env
): boolean {
  if (explicit !== undefined) return explicit;
  const raw = env.SWARM_STRICT_FV_ENV?.trim().toLowerCase();
  return raw === "1" || raw === "true";
}

export function resolveExternalPolicyLakeRoot(
  leanPolicy: 7 | 8,
  opts: {
    aeneasLakeRoot?: string;
    verityLakeRoot?: string;
    env?: NodeJS.ProcessEnv;
  } = {}
): string | undefined {
  const env = opts.env ?? process.env;
  const raw =
    leanPolicy === 7
      ? opts.aeneasLakeRoot ?? env.SWARM_AENEAS_LAKE_ROOT
      : opts.verityLakeRoot ?? env.SWARM_VERITY_LAKE_ROOT;
  const trimmed = raw?.trim();
  return trimmed && trimmed.length > 0 ? trimmed : undefined;
}

export function verifyNonVacuousWitness(
  entry: CatalogEntry,
  policyEntry: MainnetPolicyEntry,
  opts: {
    catalogDir?: string;
    swarmProofsRoot?: string;
    aeneasLakeRoot?: string;
    verityLakeRoot?: string;
    timeoutMs?: number;
    strictFvEnv?: boolean;
    skipCompile?: boolean;
    env?: NodeJS.ProcessEnv;
  } = {}
): void {
  const catalogDir = opts.catalogDir ?? CATALOG_DIR;
  const swarmProofsRoot = opts.swarmProofsRoot ?? SWARM_PROOFS_ROOT;
  const timeoutMs = opts.timeoutMs ?? 120_000;
  if (!policyEntry.nonvacuous_witness?.trim()) {
    throw new Error(
      `[NON-VACUITY GUARD] ${entry.name}: missing nonvacuous_witness path`
    );
  }
  const witnessAbs = path.join(catalogDir, policyEntry.nonvacuous_witness);
  if (!fs.existsSync(witnessAbs)) {
    throw new Error(
      `[NON-VACUITY GUARD] ${entry.name}: witness file missing at ${witnessAbs}`
    );
  }
  const src = fs.readFileSync(witnessAbs, "utf8");
  const stripped = stripLeanComments(src);
  if (/\b(sorry|admit|axiom|unsafe|native_decide)\b/.test(stripped)) {
    throw new Error(
      `[NON-VACUITY GUARD] ${entry.name}: witness ${policyEntry.nonvacuous_witness} contains forbidden token`
    );
  }
  if (/^\s*open\s+Classical\b/m.test(stripped)) {
    throw new Error(
      `[NON-VACUITY GUARD] ${entry.name}: witness ${policyEntry.nonvacuous_witness} contains top-level 'open Classical'`
    );
  }

  const effectivePolicy = entry.declaredLeanPolicy ?? policyEntry.lean_policy;
  if (effectivePolicy === 7 || effectivePolicy === 8) {
    if (!/\b(theorem|lemma|example)\b/.test(stripped)) {
      throw new Error(
        `[NON-VACUITY GUARD] ${entry.name}: external Policy v${effectivePolicy} witness ${policyEntry.nonvacuous_witness} must contain at least one theorem/lemma/example`
      );
    }
    const witnessImports = extractLeanImports(src);
    for (const modName of witnessImports) {
      if (!isAllowedExternalPolicyImport(modName, effectivePolicy)) {
        throw new Error(
          `[NON-VACUITY GUARD] ${entry.name}: witness ${policyEntry.nonvacuous_witness} has disallowed Policy v${effectivePolicy} import '${modName}'`
        );
      }
    }
    if (opts.skipCompile) {
      console.log(
        `  [nonvacuous PASS (static, Policy v${effectivePolicy})] ${entry.name}: ${policyEntry.nonvacuous_witness} passed static/import/token checks (compilation verified in isolated job)`
      );
      return;
    }
    const extLakeRoot = resolveExternalPolicyLakeRoot(effectivePolicy, opts);
    const strictFv = isStrictFvEnvEnabled(opts.strictFvEnv, opts.env);
    if (!extLakeRoot) {
      const envVar =
        effectivePolicy === 7
          ? "SWARM_AENEAS_LAKE_ROOT"
          : "SWARM_VERITY_LAKE_ROOT";
      if (strictFv) {
        throw new Error(
          `[NON-VACUITY GUARD FAILED] ${entry.name}: Policy v${effectivePolicy} witness ${policyEntry.nonvacuous_witness} requires ${envVar} to compile under its pinned Lake toolchain (strict FV mode refuses static-only fallback)`
        );
      }
      console.log(
        `  [nonvacuous PASS (static, Policy v${effectivePolicy})] ${entry.name}: ${policyEntry.nonvacuous_witness} passed static/import/token checks (set ${envVar} to compile under external Policy v${effectivePolicy} Lake toolchain)`
      );
      return;
    }
    if (!fs.existsSync(extLakeRoot)) {
      throw new Error(
        `[NON-VACUITY GUARD FAILED] ${entry.name}: Policy v${effectivePolicy} Lake root does not exist: ${extLakeRoot}`
      );
    }
    const t0 = Date.now();
    const res = spawnSync("lake", ["env", "lean", witnessAbs], {
      cwd: extLakeRoot,
      env: withElanOnPath(opts.env),
      encoding: "utf8",
      timeout: timeoutMs,
      maxBuffer: 8 * 1024 * 1024,
    });
    const combined = `${res.stdout ?? ""}\n${res.stderr ?? ""}`;
    if (
      res.error ||
      res.signal ||
      res.status !== 0 ||
      combined.includes("declaration uses 'sorry'") ||
      combined.includes("sorryAx")
    ) {
      const reason = res.error
        ? `error=${res.error.message}`
        : res.signal
        ? `signal=${res.signal}`
        : `exit=${res.status}`;
      throw new Error(
        `[NON-VACUITY GUARD FAILED] ${
          entry.name
        }: Policy v${effectivePolicy} witness ${
          policyEntry.nonvacuous_witness
        } failed Lean 4 compilation in ${extLakeRoot} (${reason}):\n${combined.slice(
          0,
          1200
        )}`
      );
    }
    console.log(
      `  [nonvacuous PASS (Policy v${effectivePolicy})] ${entry.name}: ${
        policyEntry.nonvacuous_witness
      } verified cleanly in ${extLakeRoot} (${Date.now() - t0}ms)`
    );
    return;
  }

  if (opts.skipCompile) {
    console.log(
      `  [nonvacuous PASS (static)] ${entry.name}: ${policyEntry.nonvacuous_witness} passed static/token checks (compilation verified in isolated job)`
    );
    return;
  }

  const t0 = Date.now();
  const res = spawnSync("lake", ["env", "lean", witnessAbs], {
    cwd: swarmProofsRoot,
    env: withElanOnPath(),
    encoding: "utf8",
    timeout: timeoutMs,
    maxBuffer: 8 * 1024 * 1024,
  });
  const combined = `${res.stdout ?? ""}\n${res.stderr ?? ""}`;
  if (
    res.status !== 0 ||
    combined.includes("declaration uses 'sorry'") ||
    combined.includes("sorryAx")
  ) {
    throw new Error(
      `[NON-VACUITY GUARD FAILED] ${entry.name}: witness ${
        policyEntry.nonvacuous_witness
      } failed Lean 4 compilation (exit=${res.status}):\n${combined.slice(
        0,
        1200
      )}`
    );
  }
  console.log(
    `  [nonvacuous PASS] ${entry.name}: ${
      policyEntry.nonvacuous_witness
    } verified cleanly (${Date.now() - t0}ms)`
  );
}

export async function fetchSettledMainnetIndex(
  network: string,
  fetchImpl: typeof fetch = fetch,
  apiBase: string = API_BASE
): Promise<SettledMainnetIndex> {
  const slugs = new Set<string>();
  const statementSha256s = new Set<string>();
  const taskIdBySlug = new Map<string, string>();
  const taskIdBySha = new Map<string, string>();

  const res = await fetchImpl(
    `${apiBase}/proofs?network=${encodeURIComponent(network)}&limit=500`
  );
  if (!res.ok) {
    throw new Error(
      `[SETTLED-DUPLICATE GUARD] Failed to query ${apiBase}/proofs?network=${network} (HTTP ${res.status}): refusing to seed mainnet without duplicate-settlement check.`
    );
  }
  const data = (await res.json()) as {
    proofs?: Array<{
      slug?: string;
      task_id?: string;
      state?: string;
      statement_sha256?: string;
      reward_lamports?: number;
    }>;
  };
  for (const p of data.proofs ?? []) {
    const st = String(p.state ?? "").toLowerCase();
    if (st !== "finalized" && st !== "verified") continue;
    const tid = String(p.task_id ?? "unknown");
    if (p.slug) {
      const cleanSlug = p.slug.replace(/^catalog:/, "");
      slugs.add(cleanSlug);
      taskIdBySlug.set(cleanSlug, tid);
    }
    if (p.statement_sha256) {
      const sha = p.statement_sha256.replace(/^sha256:/, "").toLowerCase();
      statementSha256s.add(sha);
      taskIdBySha.set(sha, tid);
    }
  }
  return { slugs, statementSha256s, taskIdBySlug, taskIdBySha };
}

export function assertNotPreviouslySettled(
  entry: CatalogEntry,
  settledIndex: SettledMainnetIndex,
  registry: ProofRegistryManifest
): void {
  const rawSha = sha256Hex(entry.statement).toLowerCase();
  const normSha = normalizedStatementSha256(entry.statement).toLowerCase();

  if (settledIndex.slugs.has(entry.name)) {
    throw new Error(
      `[SETTLED-DUPLICATE GUARD] Refusing to seed '${
        entry.name
      }' on mainnet: slug was ALREADY proved and settled on mainnet (task ${
        settledIndex.taskIdBySlug.get(entry.name) ?? "unknown"
      }).`
    );
  }
  if (settledIndex.statementSha256s.has(rawSha)) {
    throw new Error(
      `[SETTLED-DUPLICATE GUARD] Refusing to seed '${
        entry.name
      }' on mainnet: exact statement_sha256 ${rawSha.slice(
        0,
        16
      )}... was ALREADY proved and settled on mainnet (task ${
        settledIndex.taskIdBySha.get(rawSha) ?? "unknown"
      }).`
    );
  }
  if (settledIndex.statementSha256s.has(normSha)) {
    throw new Error(
      `[SETTLED-DUPLICATE GUARD] Refusing to seed '${
        entry.name
      }' on mainnet: normalized statement_sha256 ${normSha.slice(
        0,
        16
      )}... was ALREADY proved and settled on mainnet (task ${
        settledIndex.taskIdBySha.get(normSha) ?? "unknown"
      }).`
    );
  }
  const aliasKey = `catalog:${entry.name}`;
  const promotedId =
    registry.aliases?.[aliasKey] ?? registry.aliases?.[entry.name];
  if (promotedId) {
    const mod = registry.modules.find((m) => m.module_id === promotedId);
    if (mod && (mod.status ?? "active").toLowerCase() === "active") {
      throw new Error(
        `[SETTLED-DUPLICATE GUARD] Refusing to seed '${entry.name}' on mainnet: already promoted as active module '${mod.module_name}' in proofs/SwarmProofs/registry.json.`
      );
    }
  }
}

export function loadCatalog(includeSolvable = false): CatalogEntry[] {
  const entries: CatalogEntry[] = [];
  const kinds: Array<"open" | "solvable"> = includeSolvable
    ? ["open", "solvable"]
    : ["open"];
  for (const kind of kinds) {
    const dir = path.join(CATALOG_DIR, kind);
    for (const f of fs.readdirSync(dir).sort()) {
      if (
        !f.endsWith(".lean") ||
        f.endsWith(".proof.lean") ||
        f.endsWith(".nonvacuous.lean")
      ) {
        continue;
      }
      const name = f.replace(/\.lean$/, "");
      const proofPath = path.join(dir, `${name}.proof.lean`);
      const sanityPath = path.join(dir, `${name}.sanity.ts`);
      const companionProof = fs.existsSync(proofPath)
        ? fs.readFileSync(proofPath, "utf8").trimEnd()
        : undefined;
      const sanityScriptPath = fs.existsSync(sanityPath)
        ? sanityPath
        : undefined;
      // Exact file bytes preserved so on-chain `statement_sha256` matches canonical disk file byte-for-byte (B1).
      const statement = fs.readFileSync(path.join(dir, f), "utf8");
      const headerMeta = parseStatementHeaderMeta(statement);
      const chainMeta = CHAIN_TASK_CONFIG[name];
      const frontierMeta = FRONTIER_TASK_CONFIG[name];
      if (
        headerMeta.dependsOn &&
        chainMeta?.dependsOn &&
        headerMeta.dependsOn !== chainMeta.dependsOn
      ) {
        throw new Error(
          `Mismatched dependsOn for ${name}: header='${headerMeta.dependsOn}' vs CHAIN_TASK_CONFIG='${chainMeta.dependsOn}'`
        );
      }
      const dependsOn = headerMeta.dependsOn ?? chainMeta?.dependsOn;
      if (
        headerMeta.disproofEmbargoHours !== undefined &&
        frontierMeta?.disproofEmbargoHours !== undefined &&
        headerMeta.disproofEmbargoHours !== frontierMeta.disproofEmbargoHours
      ) {
        throw new Error(
          `Mismatched disproofEmbargoHours for ${name}: header='${headerMeta.disproofEmbargoHours}' vs FRONTIER_TASK_CONFIG='${frontierMeta.disproofEmbargoHours}'`
        );
      }
      const disproofEmbargoHours =
        headerMeta.disproofEmbargoHours ?? frontierMeta?.disproofEmbargoHours;
      const defaultEscrowLamports = chainMeta
        ? chainMeta.escrowLamports
        : frontierMeta
        ? frontierMeta.escrowLamports
        : name.startsWith("tier1-")
        ? 5_000_000
        : name.startsWith("tier2-")
        ? 15_000_000
        : name.startsWith("millennium-sub-")
        ? 30_000_000
        : name.startsWith("millennium-")
        ? 50_000_000
        : undefined;
      entries.push({
        name,
        kind,
        program: chainMeta
          ? "millennium-chains"
          : MILLENNIUM_TASKS.has(name)
          ? "millennium-rh-weil-gram"
          : LADDER_TASKS.has(name)
          ? "lemma-ladder"
          : "general",
        statement,
        companionProof,
        sanityScriptPath,
        defaultEscrowLamports,
        customCta: chainMeta?.cta ?? frontierMeta?.cta,
        dependsOn,
        declaredLeanPolicy: headerMeta.leanPolicy,
        parentSlug: frontierMeta?.parentSlug,
        parentSubgoalIndex: frontierMeta?.parentSubgoalIndex,
        embargoHours: frontierMeta?.embargoHours,
        disproofEmbargoHours,
        parentLinkVisibility: frontierMeta?.parentLinkVisibility,
        aeneasCrates: headerMeta.aeneasCrates,
        verityContracts: headerMeta.verityContracts,
        scopeComponents: headerMeta.scopeComponents,
        sourcePaths: headerMeta.sourcePaths,
      });
    }
  }
  return entries;
}

/**
 * Static quantifier-order audit: rejects any open problem where an existential
 * bounding constant `∃ (C : ℝ)` or `∃ C` is placed INSIDE a universal quantifier.
 */
export function assertOuterExistentialQuantifierOrder(
  entry: CatalogEntry
): void {
  const propIdx = entry.statement.indexOf("def statementProp");
  const body = propIdx >= 0 ? entry.statement.slice(propIdx) : entry.statement;
  const forallMatch = body.search(/∀\s*\(\s*[nNGP]\b/);
  const existsCMatch = body.search(/∃\s*\(?\s*C\s*:/);
  if (forallMatch >= 0 && existsCMatch > forallMatch) {
    throw new Error(
      `[ANTI-VACUITY GATE FAILED] ${entry.name}: existential constant '∃ C' appears AFTER universal quantifier '∀' in statementProp. Move '∃ (C : ℝ), 0 ≤ C ∧' outside '∀' so C cannot be chosen pointwise!`
    );
  }
}

/**
 * Verifies that a policy-4 statement satisfies `proof_registry::compose_generated_module`
 * token, boundary, import, and SPDX-instruction invariants.
 */
export function assertRegistryComposableStatement(entry: CatalogEntry): void {
  const strippedCode = stripLeanComments(entry.statement);
  for (const sub of FORBIDDEN_COMPOSITION_SUBSTRINGS) {
    if (strippedCode.includes(sub)) {
      throw new Error(
        `[COMPOSABILITY GATE FAILED] ${entry.name} contains forbidden substring '${sub}' (rejected by proof_registry::compose_generated_module)`
      );
    }
  }
  const forbiddenSet = new Set<string>(FORBIDDEN_SHARED_WORD_TOKENS);
  const codeWords = strippedCode.split(/[^\p{L}\p{N}_']+/u).filter(Boolean);
  for (const word of codeWords) {
    if (forbiddenSet.has(word)) {
      throw new Error(
        `[COMPOSABILITY GATE FAILED] ${entry.name} contains forbidden declaration/command token '${word}' (rejected by proof_registry::compose_generated_module)`
      );
    }
  }
  for (const line of entry.statement.split("\n")) {
    const trimmed = line.trimStart();
    if (trimmed.startsWith("import ") || trimmed.startsWith("import\t")) {
      const withoutComment = trimmed.split("--")[0];
      const mods = withoutComment
        .replace(/^import\s+/, "")
        .split(/\s+/)
        .filter(Boolean);
      for (const modName of mods) {
        if (
          modName.startsWith("SwarmProofs") &&
          !modName.startsWith("SwarmProofs.Generated.H") &&
          !ALLOWED_SWARM_LIBRARY_IMPORTS.has(modName)
        ) {
          throw new Error(
            `[COMPOSABILITY GATE FAILED] ${entry.name} imports noncanonical SwarmProofs module '${modName}'`
          );
        }
      }
    }
  }
  if (
    entry.name.startsWith("chain-") &&
    !entry.statement.includes("SPDX-License-Identifier: Apache-2.0")
  ) {
    throw new Error(
      `[COMPOSABILITY GATE FAILED] ${entry.name} docstring must instruct solvers to include '-- SPDX-License-Identifier: Apache-2.0'`
    );
  }
}

/**
 * Rewrites `def statementProp` to `def statementPropOrig` and defines
 * `def statementProp : Prop := ¬ statementPropOrig`.
 */
export function negateStatementProp(statement: string): string {
  const defRegex = /^(\s*(?:noncomputable\s+)?def\s+)statementProp(\b)/m;
  if (!defRegex.test(statement)) {
    throw new Error(
      "negateStatementProp: statement does not declare `def statementProp`"
    );
  }
  const renamed = statement.replace(defRegex, "$1statementPropOrig$2");
  return `${renamed.trimEnd()}\n\ndef statementProp : Prop := ¬ statementPropOrig\n`;
}

function mapSwarmImportToRelativeFiles(modName: string): string[] {
  if (!ALLOWED_SWARM_LIBRARY_IMPORTS.has(modName)) {
    throw new Error(`Unsupported SwarmProofs library import '${modName}'`);
  }
  return [`${modName.replace(/\./g, "/")}.lean`];
}

const BRIDGE_ONLY_DEF_IMPORTS = new Set([
  "import Mathlib.NumberTheory.Primorial",
  "import Mathlib.NumberTheory.ArithmeticFunction.Defs",
  "import Mathlib.NumberTheory.ArithmeticFunction.Moebius",
  "import Mathlib.NumberTheory.ArithmeticFunction.Misc",
  "import Mathlib.NumberTheory.Harmonic.Defs",
]);

function stripDefsFileForInlineCompat(raw: string): {
  imports: string[];
  body: string;
} {
  const withoutLicense = raw.replace(
    /^\s*\/-[\s\S]*?SPDX-License-Identifier:[\s\S]*?-\/\s*/,
    ""
  );
  const bridgeCutIdx = withoutLicense.search(
    /\n(?:\/-- Canonical bridge lemma|theorem bridge_)/
  );
  const defsPart =
    bridgeCutIdx >= 0 ? withoutLicense.slice(0, bridgeCutIdx) : withoutLicense;
  const imports: string[] = [];
  const keptLines: string[] = [];
  let inGuard = false;
  for (const line of defsPart.split("\n")) {
    const trimmed = line.trim();
    if (trimmed.startsWith("#guard ") || trimmed.startsWith("#guard\t")) {
      inGuard = true;
      continue;
    }
    if (inGuard) {
      if (
        trimmed === "" ||
        /^(?:def|noncomputable|abbrev|structure|inductive|mutual|theorem|lemma|end|namespace|\/-|--|#)/.test(
          trimmed
        )
      ) {
        inGuard = false;
      } else {
        continue;
      }
    }
    if (trimmed.startsWith("import ") || trimmed.startsWith("import\t")) {
      if (!BRIDGE_ONLY_DEF_IMPORTS.has(trimmed)) {
        imports.push(trimmed);
      }
      continue;
    }
    if (trimmed === "namespace SwarmProofs" || trimmed === "end SwarmProofs") {
      continue;
    }
    keptLines.push(line.replace(/^(\s*)@\[simp\]\s+/, "$1"));
  }
  return { imports, body: keptLines.join("\n").trim() };
}

/**
 * Returns any `SwarmProofs.Chains.*.Defs.V*` modules imported by `statement` that are
 * not yet present at the runner's baked `swarm_proofs_rev` commit in git history.
 * Used to fail closed during real seeding and to inline unbaked Defs on composable v4.33.0-rc2
 * during pre-rollout `--check-only` PR/CI verification.
 */
export function findUnbakedSwarmDefsImports(
  statement: string,
  runnerSwarmProofsRev?: string,
  repoRoot: string = REPO_ROOT
): string[] {
  if (
    !runnerSwarmProofsRev ||
    !/^[0-9a-f]{7,40}$/i.test(runnerSwarmProofsRev)
  ) {
    return [];
  }
  const mods: string[] = [];
  for (const line of statement.split("\n")) {
    const trimmed = line.trim();
    if (!trimmed.startsWith("import ") && !trimmed.startsWith("import\t")) {
      continue;
    }
    const withoutComment = trimmed.split("--")[0];
    for (const modName of withoutComment
      .replace(/^import\s+/, "")
      .split(/\s+/)
      .filter(Boolean)) {
      if (
        ALLOWED_SWARM_LIBRARY_IMPORTS.has(modName) &&
        !mods.includes(modName)
      ) {
        mods.push(modName);
      }
    }
  }
  if (mods.length === 0) return [];

  const revCheck = spawnSync(
    "git",
    ["cat-file", "-e", `${runnerSwarmProofsRev}^{commit}`],
    { cwd: repoRoot, encoding: "utf8" }
  );
  if (revCheck.status !== 0) {
    return [];
  }

  const unbaked: string[] = [];
  for (const modName of mods) {
    const relPath = `proofs/SwarmProofs/${modName.replace(/\./g, "/")}.lean`;
    const fileCheck = spawnSync(
      "git",
      ["cat-file", "-e", `${runnerSwarmProofsRev}:${relPath}`],
      { cwd: repoRoot, encoding: "utf8" }
    );
    if (fileCheck.status !== 0) {
      unbaked.push(modName);
    }
  }
  return unbaked;
}

/**
 * Compatibility bridge for `--check-only` runner probes while runner image rollout is pending:
 * inlines `SwarmProofs.Chains.*.Defs.V1` into the runner check payload when
 * runner `/health` does not yet report `composable: true` or lacks newly added Defs modules.
 */
export function inlineSwarmProofsImportsForCompat(
  statement: string,
  swarmProofsRoot: string = SWARM_PROOFS_ROOT
): string {
  const hoistedImports = new Set<string>();
  const inlinedRelFiles = new Set<string>();
  const inlinedBodies: string[] = [];
  const remainingLines: string[] = [];

  const inlineModRecursive = (modName: string): void => {
    for (const rel of mapSwarmImportToRelativeFiles(modName)) {
      if (inlinedRelFiles.has(rel)) continue;
      inlinedRelFiles.add(rel);
      const fullPath = path.join(swarmProofsRoot, rel);
      const raw = fs.readFileSync(fullPath, "utf8");
      const parsed = stripDefsFileForInlineCompat(raw);
      for (const imp of parsed.imports) {
        const impMods = imp
          .split("--")[0]
          .replace(/^import\s+/, "")
          .split(/\s+/)
          .filter(Boolean);
        for (const subMod of impMods) {
          if (subMod.startsWith("SwarmProofs")) {
            inlineModRecursive(subMod);
          } else {
            hoistedImports.add(`import ${subMod}`);
          }
        }
      }
      if (parsed.body) inlinedBodies.push(parsed.body);
    }
  };

  for (const line of statement.split("\n")) {
    const trimmed = line.trim();
    if (trimmed.startsWith("import ") || trimmed.startsWith("import\t")) {
      const withoutComment = trimmed.split("--")[0];
      const mods = withoutComment
        .replace(/^import\s+/, "")
        .split(/\s+/)
        .filter(Boolean);
      for (const modName of mods) {
        if (modName.startsWith("SwarmProofs")) {
          inlineModRecursive(modName);
        } else {
          hoistedImports.add(`import ${modName}`);
        }
      }
      continue;
    }
    remainingLines.push(line);
  }

  if (inlinedRelFiles.size === 0) {
    return statement;
  }

  const parts: string[] = [];
  if (hoistedImports.size > 0) {
    parts.push([...hoistedImports].join("\n"));
  }
  if (inlinedBodies.length > 0) {
    parts.push(inlinedBodies.join("\n\n"));
  }
  parts.push(remainingLines.join("\n").trim());
  return parts.join("\n\n") + "\n";
}

/**
 * Builds a combined statement testing whether `parentStatementProp → childStatementProp`
 * is a 1-line consequence of Rung N + Mathlib.
 */
export function buildParentImplicationStatement(
  parentRawStatement: string,
  childRawStatement: string,
  compatInline: boolean,
  swarmProofsRoot: string = SWARM_PROOFS_ROOT
): string {
  const defRegex = /^(\s*(?:noncomputable\s+)?def\s+)statementProp(\b)/m;
  if (!defRegex.test(parentRawStatement) || !defRegex.test(childRawStatement)) {
    throw new Error(
      "buildParentImplicationStatement: parent and child must both define statementProp"
    );
  }
  const imports = new Set<string>();
  const stripImports = (src: string): string => {
    const out: string[] = [];
    for (const line of src.split("\n")) {
      const t = line.trim();
      if (t.startsWith("import ") || t.startsWith("import\t")) {
        imports.add(t);
        continue;
      }
      out.push(line);
    }
    return out.join("\n").trim();
  };

  const parentBody = stripImports(parentRawStatement).replace(
    defRegex,
    "$1parentStatementProp$2"
  );
  const childBody = stripImports(childRawStatement).replace(
    defRegex,
    "$1childStatementProp$2"
  );
  const combined =
    `${[...imports].join("\n")}\n\n` +
    `${parentBody}\n\n` +
    `${childBody}\n\n` +
    `def statementProp : Prop := parentStatementProp → childStatementProp\n`;

  return compatInline
    ? inlineSwarmProofsImportsForCompat(combined, swarmProofsRoot)
    : combined;
}

export function hasExistentialUniversalStructure(statement: string): boolean {
  const propIdx = statement.indexOf("def statementProp");
  const body = propIdx >= 0 ? statement.slice(propIdx) : statement;
  return body.includes("∃") && body.includes("∀");
}

export function resolveBridgeLemmasForStatement(rawStatement: string): {
  defsModules: string[];
  unfoldDefs: string[];
  wrapperDefs: string[];
  bridgeLemmas: string[];
} {
  const importedDefs: string[] = [];
  for (const line of rawStatement.split("\n")) {
    const trimmed = line.trim();
    if (!trimmed.startsWith("import ") && !trimmed.startsWith("import\t")) {
      continue;
    }
    const withoutComment = trimmed.split("--")[0];
    const mods = withoutComment
      .replace(/^import\s+/, "")
      .split(/\s+/)
      .filter(Boolean);
    for (const modName of mods) {
      if (modName in BRIDGE_LEMMAS_BY_DEFS_MODULE) {
        if (!importedDefs.includes(modName)) importedDefs.push(modName);
      }
    }
  }
  const localDecls = new Set<string>();
  for (const line of stripLeanComments(rawStatement).split("\n")) {
    const m = line.match(
      /^\s*(?:(?:private|protected|noncomputable)\s+)*(?:def|abbrev|theorem|lemma|structure|inductive)\s+([A-Za-z_][A-Za-z0-9_']*)\b/
    );
    if (m) localDecls.add(m[1]);
  }
  const defsModules =
    importedDefs.length > 0
      ? importedDefs
      : Object.entries(BRIDGE_LEMMAS_BY_DEFS_MODULE)
          .filter(([modName, lems]) => {
            if (lems.length === 0) return false;
            const modSymbols = [
              ...(UNFOLD_DEFS_BY_MODULE[modName] ?? []),
              ...(WRAPPER_DEFS_BY_MODULE[modName] ?? []),
            ];
            return !modSymbols.some((sym) => localDecls.has(sym));
          })
          .map(([modName]) => modName);
  const unfoldSet = new Set<string>();
  const wrapperSet = new Set<string>();
  const bridgeSet = new Set<string>();
  for (const mod of defsModules) {
    for (const d of UNFOLD_DEFS_BY_MODULE[mod] ?? []) unfoldSet.add(d);
    for (const w of WRAPPER_DEFS_BY_MODULE[mod] ?? []) wrapperSet.add(w);
    for (const lem of BRIDGE_LEMMAS_BY_DEFS_MODULE[mod] ?? [])
      bridgeSet.add(lem);
  }
  return {
    defsModules,
    unfoldDefs: [...unfoldSet],
    wrapperDefs: [...wrapperSet],
    bridgeLemmas: [...bridgeSet],
  };
}

export type MathlibProbeKind =
  | "exact"
  | "solve-by-elim"
  | "apply-assumption"
  | "hint"
  | "aesop";

export type MathlibProbeClassification = "SOLVED" | "EXHAUSTED";

export function classifyMathlibProbeSlice(
  kind: MathlibProbeKind,
  theoremIdent: string,
  slice: string
): MathlibProbeClassification {
  for (const marker of MATHLIB_FAIL_CLOSED_MARKERS) {
    if (slice.includes(marker)) {
      throw new Error(
        `[MATHLIB SEARCH FAIL-CLOSED] Probe '${theoremIdent}' (${kind}) hit resource/malformed failure '${marker}':\n${slice}`
      );
    }
  }

  const noAxiomsLine = `'${theoremIdent}' does not depend on any axioms`;
  const depRegex = new RegExp(
    `'${theoremIdent.replace(
      /[.*+?^${}()|[\]\\]/g,
      "\\$&"
    )}' depends on axioms: \\[([^\\]]*)\\]`
  );
  const depMatch = slice.match(depRegex);
  const sawNoAxioms = slice.includes(noAxiomsLine);
  if (!sawNoAxioms && !depMatch) {
    throw new Error(
      `[MATHLIB SEARCH FAIL-CLOSED] Probe '${theoremIdent}' (${kind}) missing '#print axioms' confirmation:\n${slice}`
    );
  }
  const axioms = depMatch
    ? depMatch[1]
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean)
    : [];
  const hasSorryAx = axioms.includes("sorryAx");
  const hasError = /(?:^|\n).*?:\d+:\d+:\s*error:/m.test(slice);
  if (!hasSorryAx && slice.includes("error: No goals to be solved")) {
    return "SOLVED";
  }

  switch (kind) {
    case "exact": {
      if (!hasError && !hasSorryAx) return "SOLVED";
      if (hasSorryAx && slice.includes("`exact?` could not close the goal")) {
        return "EXHAUSTED";
      }
      throw new Error(
        `[MATHLIB SEARCH FAIL-CLOSED] Unexpected 'exact?' output on '${theoremIdent}':\n${slice}`
      );
    }
    case "solve-by-elim": {
      if (!hasError && !hasSorryAx) return "SOLVED";
      if (hasSorryAx && slice.includes("swarm_solve_by_elim: exhausted")) {
        return "EXHAUSTED";
      }
      throw new Error(
        `[MATHLIB SEARCH FAIL-CLOSED] Unexpected 'solve_by_elim' output on '${theoremIdent}':\n${slice}`
      );
    }
    case "apply-assumption": {
      if (!hasError && !hasSorryAx) return "SOLVED";
      if (hasSorryAx && slice.includes("swarm_apply_assumption: exhausted (")) {
        return "EXHAUSTED";
      }
      throw new Error(
        `[MATHLIB SEARCH FAIL-CLOSED] Unexpected 'swarm_apply_assumption' output on '${theoremIdent}':\n${slice}`
      );
    }
    case "hint": {
      if (slice.includes("🎉") || (!hasError && !hasSorryAx)) {
        return "SOLVED";
      }
      if (
        hasSorryAx &&
        (slice.includes("No suggestions available") ||
          slice.includes("Try these:"))
      ) {
        return "EXHAUSTED";
      }
      throw new Error(
        `[MATHLIB SEARCH FAIL-CLOSED] Unexpected 'hint' output on '${theoremIdent}':\n${slice}`
      );
    }
    case "aesop": {
      if (!hasError && !hasSorryAx) return "SOLVED";
      if (
        hasSorryAx &&
        (slice.includes("failed to prove the goal after exhaustive search") ||
          slice.includes("Tactic `aesop` failed, made no progress") ||
          slice.includes("tactic 'aesop' failed, made no progress"))
      ) {
        return "EXHAUSTED";
      }
      throw new Error(
        `[MATHLIB SEARCH FAIL-CLOSED] Unexpected 'aesop' output on '${theoremIdent}':\n${slice}`
      );
    }
  }
}

export interface MathlibProbeSpec {
  label: string;
  kind: MathlibProbeKind;
  targetExpr: string;
  tacticBody: string;
  maxHeartbeats: number;
}

export interface MathlibSearchGateResult {
  entryName: string;
  probeCount: number;
  elapsedMs: number;
  probeVerdicts: Record<string, MathlibProbeClassification>;
}

function envWithElanPath(): NodeJS.ProcessEnv {
  const elanBin = path.join(os.homedir(), ".elan", "bin");
  const curPath = process.env.PATH ?? "";
  return {
    ...process.env,
    PATH: curPath.includes(elanBin) ? curPath : `${elanBin}:${curPath}`,
  };
}

export function isLocalLakeAvailable(
  swarmProofsRoot: string = SWARM_PROOFS_ROOT
): boolean {
  if (!fs.existsSync(path.join(swarmProofsRoot, ".lake"))) return false;
  const res = spawnSync("lake", ["--version"], {
    cwd: swarmProofsRoot,
    env: envWithElanPath(),
    encoding: "utf8",
    timeout: 10_000,
  });
  return res.status === 0;
}

function stripAllImports(raw: string): string {
  return raw
    .split("\n")
    .filter((line) => {
      const t = line.trim();
      return !t.startsWith("import ") && !t.startsWith("import\t");
    })
    .join("\n")
    .trim();
}

export function buildMathlibProbeSpecsForEntry(
  rawStatement: string,
  hasParentImplication: boolean
): MathlibProbeSpec[] {
  const { wrapperDefs, bridgeLemmas } =
    resolveBridgeLemmasForStatement(rawStatement);
  const dsimpAll =
    wrapperDefs.length > 0
      ? `  (try dsimp only [${wrapperDefs.join(", ")}] at *)\n`
      : "";
  const simpAll =
    bridgeLemmas.length > 0
      ? `  (try simp only [${bridgeLemmas.join(", ")}] at *)\n`
      : "";

  const normPos = dsimpAll + simpAll;
  const normNeg = dsimpAll + simpAll;
  const normDep = dsimpAll + simpAll;

  const specs: MathlibProbeSpec[] = [
    // Place `apply-assumption` FIRST so zero earlier theorems exist in the environment when `librarySearch` scans!
    {
      label: "positive-apply-assumption",
      kind: "apply-assumption",
      targetExpr: "statementProp",
      maxHeartbeats: 0,
      tacticBody:
        `  unfold statementProp\n` +
        `  intros\n` +
        normPos +
        `  intros\n` +
        `  swarm_apply_assumption`,
    },
    {
      label: "negative-apply-assumption",
      kind: "apply-assumption",
      targetExpr: "¬ statementProp",
      maxHeartbeats: 0,
      tacticBody:
        `  unfold statementProp\n` +
        `  intro __h_neg\n` +
        normNeg +
        `  swarm_apply_assumption`,
    },
    {
      label: "positive-solve-by-elim",
      kind: "solve-by-elim",
      targetExpr: "statementProp",
      maxHeartbeats: 0,
      tacticBody:
        `  unfold statementProp\n` +
        `  intros\n` +
        normPos +
        `  intros\n` +
        `  first | done | solve_by_elim (maxDepth := 4) | fail "swarm_solve_by_elim: exhausted"`,
    },
    {
      label: "negative-solve-by-elim",
      kind: "solve-by-elim",
      targetExpr: "¬ statementProp",
      maxHeartbeats: 0,
      tacticBody:
        `  unfold statementProp\n` +
        `  intro __h_neg\n` +
        normNeg +
        `  first | done | solve_by_elim (maxDepth := 4) | fail "swarm_solve_by_elim: exhausted"`,
    },
    {
      label: "positive-exact",
      kind: "exact",
      targetExpr: "statementProp",
      maxHeartbeats: 0,
      tacticBody:
        `  unfold statementProp\n` +
        `  intros\n` +
        normPos +
        `  intros\n` +
        `  first | (refine And.intro ?_ ?_ <;> exact?) | exact?`,
    },
    {
      label: "negative-exact",
      kind: "exact",
      targetExpr: "¬ statementProp",
      maxHeartbeats: 0,
      tacticBody: `  unfold statementProp\n` + normPos + `  exact?`,
    },
    {
      label: "positive-hint",
      kind: "hint",
      targetExpr: "statementProp",
      maxHeartbeats: 0,
      tacticBody:
        `  unfold statementProp\n` +
        `  repeat intro\n` +
        normPos +
        `  repeat intro\n` +
        `  hint`,
    },
    {
      label: "negative-hint",
      kind: "hint",
      targetExpr: "¬ statementProp",
      maxHeartbeats: 0,
      tacticBody:
        `  unfold statementProp\n` + `  intro __h_neg\n` + normNeg + `  hint`,
    },
    {
      label: "positive-aesop",
      kind: "aesop",
      targetExpr: "statementProp",
      maxHeartbeats: 0,
      tacticBody:
        `  unfold statementProp\n` +
        `  intros\n` +
        normPos +
        `  intros\n` +
        `  aesop (config := { maxRuleApplicationDepth := 30, maxRuleApplications := 200 })`,
    },
    {
      label: "negative-aesop",
      kind: "aesop",
      targetExpr: "¬ statementProp",
      maxHeartbeats: 0,
      tacticBody:
        `  unfold statementProp\n` +
        `  intro __h_neg\n` +
        normNeg +
        `  aesop (config := { maxRuleApplicationDepth := 30, maxRuleApplications := 200 })`,
    },
  ];

  if (hasParentImplication) {
    specs.push(
      {
        label: "dependency-exact",
        kind: "exact",
        targetExpr: "parentStatementProp → statementProp",
        maxHeartbeats: 0,
        tacticBody:
          `  unfold parentStatementProp statementProp\n` +
          `  intro __h_parent\n` +
          `  intros\n` +
          normDep +
          `  exact?`,
      },
      {
        label: "dependency-aesop",
        kind: "aesop",
        targetExpr: "parentStatementProp → statementProp",
        maxHeartbeats: 0,
        tacticBody:
          `  unfold parentStatementProp statementProp\n` +
          `  intro __h_parent\n` +
          `  intros\n` +
          normDep +
          `  aesop (config := { maxRuleApplicationDepth := 30, maxRuleApplications := 200 })`,
      }
    );
  }

  return specs;
}

export interface RunMathlibSearchOptions {
  swarmProofsRoot?: string;
  promotedDependencyModuleName?: string;
  parentRawStatement?: string;
  wallTimeoutMs?: number;
  onlyLabels?: Set<string>;
}

/**
 * Runs the full-`import Mathlib` + `Defs.V1` bridge-lemma search gate via `lake env lean`
 * inside `proofs/SwarmProofs`, enforcing `set_option maxHeartbeats 0` + 600s OS wall-clock
 * fail-closed cap and strict exhaustion parsing on every probe.
 */
export function runFullMathlibSearchProbes(
  entry: CatalogEntry,
  opts: RunMathlibSearchOptions = {}
): MathlibSearchGateResult {
  const swarmProofsRoot = opts.swarmProofsRoot ?? SWARM_PROOFS_ROOT;
  const wallTimeoutMs = opts.wallTimeoutMs ?? 600_000;
  const t0 = Date.now();

  const combinedForImports = opts.parentRawStatement
    ? `${opts.parentRawStatement}\n${entry.statement}`
    : entry.statement;
  const { defsModules } = resolveBridgeLemmasForStatement(combinedForImports);

  const headerLines = [
    "import Mathlib",
    ...defsModules.map((m) => `import ${m}`),
    ...(opts.promotedDependencyModuleName
      ? [`import ${opts.promotedDependencyModuleName}`]
      : []),
    "",
    "set_option linter.unusedTactic false",
    "set_option linter.unusedSimpArgs false",
    "set_option linter.unreachableTactic false",
    "set_option linter.style.nameCheck false",
    "set_option maxRecDepth 16384",
    "",
    'elab "swarm_apply_assumption" : tactic => do',
    "  let goal ← Lean.Elab.Tactic.getMainGoal",
    "  goal.withContext do",
    "    let savedMCtx ← Lean.getMCtx",
    "    match ← Lean.Meta.LibrarySearch.librarySearch goal",
    "      (fun gs => Lean.Meta.LibrarySearch.solveByElim [] false gs 1) with",
    "    | none =>",
    "      Lean.Elab.Tactic.setGoals []",
    '      Lean.logInfo "swarm_apply_assumption: closed"',
    "    | some #[] =>",
    '      throwError "swarm_apply_assumption: exhausted (0 partial candidates)"',
    "    | some candidates =>",
    "      for (remGoals, candMCtx) in candidates do",
    "        Lean.setMCtx candMCtx",
    "        let closedAll ← (Lean.Meta.withAssignableSyntheticOpaque do",
    "          for (g : Lean.MVarId) in remGoals do",
    "            let assigned ← Lean.MVarId.isAssigned g",
    "            if !assigned then",
    "              Lean.MVarId.assumption g",
    "          let proofExpr ← Lean.instantiateMVars (Lean.mkMVar goal)",
    "          return (!proofExpr.hasExprMVar && !proofExpr.hasLevelMVar)) <|> pure false",
    "        if closedAll then",
    "          Lean.Elab.Tactic.setGoals []",
    '          Lean.logInfo "swarm_apply_assumption: closed"',
    "          return",
    "      Lean.setMCtx savedMCtx",
    '      throwError s!"swarm_apply_assumption: exhausted ({candidates.size} partial candidates, none closed by assumption)"',
    "",
  ];

  let parentDecls = "";
  if (opts.parentRawStatement) {
    const defRegex = /^(\s*(?:noncomputable\s+)?def\s+)statementProp(\b)/m;
    parentDecls =
      stripAllImports(opts.parentRawStatement).replace(
        defRegex,
        "$1parentStatementProp$2"
      ) + "\n\n";
  }

  const childDecls = stripAllImports(entry.statement);
  let specs = buildMathlibProbeSpecsForEntry(
    combinedForImports,
    Boolean(opts.parentRawStatement)
  );
  if (opts.onlyLabels) {
    specs = specs.filter((s) => opts.onlyLabels!.has(s.label));
  }

  const probeBlocks: string[] = [];
  specs.forEach((spec, idx) => {
    const guardName = `__SwarmProbeGuard_${idx}`;
    const thmName = `__swarm_probe_${idx}_${spec.label.replace(/-/g, "_")}`;
    probeBlocks.push(
      `#check "===SWARM_PROBE_BEGIN:${spec.label}==="\n` +
        `private structure ${guardName} : Type where dummy : Unit\n` +
        `set_option maxHeartbeats ${spec.maxHeartbeats} in\n` +
        `theorem ${thmName} : ${guardName} → (${spec.targetExpr}) := by\n` +
        `  intro __g; clear __g\n` +
        `${spec.tacticBody}\n` +
        `#print axioms ${thmName}\n` +
        `#check "===SWARM_PROBE_END:${spec.label}==="\n`
    );
  });

  const fullLeanSource =
    headerLines.join("\n") +
    parentDecls +
    childDecls +
    "\n\n" +
    probeBlocks.join("\n");

  const proc = spawnSync("lake", ["env", "lean", "--stdin"], {
    cwd: swarmProofsRoot,
    env: envWithElanPath(),
    input: fullLeanSource,
    encoding: "utf8",
    timeout: wallTimeoutMs,
    maxBuffer: 32 * 1024 * 1024,
  });

  if (proc.error) {
    throw new Error(
      `[MATHLIB SEARCH FAIL-CLOSED] ${entry.name}: lake env lean execution error/timeout: ${proc.error.message}`
    );
  }
  if (proc.signal) {
    throw new Error(
      `[MATHLIB SEARCH FAIL-CLOSED] ${entry.name}: lake env lean killed by signal ${proc.signal}`
    );
  }

  const combinedOut = `${proc.stdout ?? ""}\n${proc.stderr ?? ""}`;
  const firstMarkerIdx = combinedOut.indexOf("===SWARM_PROBE_BEGIN:");
  const preamble =
    firstMarkerIdx >= 0 ? combinedOut.slice(0, firstMarkerIdx) : combinedOut;
  if (/(?:^|\n).*?:\d+:\d+:\s*error:/m.test(preamble)) {
    throw new Error(
      `[MATHLIB SEARCH FAIL-CLOSED] ${entry.name}: statement failed elaboration before probes:\n${preamble}`
    );
  }

  const probeVerdicts: Record<string, MathlibProbeClassification> = {};
  specs.forEach((spec, idx) => {
    const beginTag = `"===SWARM_PROBE_BEGIN:${spec.label}===" : String`;
    const endTag = `"===SWARM_PROBE_END:${spec.label}===" : String`;
    const bIdx = combinedOut.indexOf(beginTag);
    const eIdx = combinedOut.indexOf(endTag);
    if (bIdx < 0 || eIdx < 0 || eIdx < bIdx) {
      throw new Error(
        `[MATHLIB SEARCH FAIL-CLOSED] ${entry.name}: missing delimiter output for probe '${spec.label}':\n${combinedOut}`
      );
    }
    const slice = combinedOut.slice(bIdx + beginTag.length, eIdx);
    const thmName = `__swarm_probe_${idx}_${spec.label.replace(/-/g, "_")}`;
    const verdict = classifyMathlibProbeSlice(spec.kind, thmName, slice);
    probeVerdicts[spec.label] = verdict;
  });

  const reportOrder = [...specs].sort((a, b) => {
    const rank = (k: string) =>
      k === "exact"
        ? 0
        : k === "apply-assumption" || k === "solve-by-elim"
        ? 1
        : k === "hint"
        ? 2
        : 3;
    return rank(a.kind) - rank(b.kind);
  });
  for (const spec of reportOrder) {
    if (probeVerdicts[spec.label] === "SOLVED") {
      throw new Error(
        `[ANTI-VACUITY / TRIVIALITY GATE FAILED] ${entry.name} was solved trivially by full-Mathlib probe '${spec.label}'! Refusing to seed.`
      );
    }
  }

  return {
    entryName: entry.name,
    probeCount: specs.length,
    elapsedMs: Date.now() - t0,
    probeVerdicts,
  };
}

export const DEFAULT_RUNNER_URL =
  process.env.LEAN_RUNNER_URL ??
  "https://shillbot-lean-runner-wjucctfqta-uc.a.run.app";

export function getRunnerIdToken(_audience?: string): string {
  if (process.env.RUNNER_ID_TOKEN) return process.env.RUNNER_ID_TOKEN;
  try {
    return execSync(`gcloud auth print-identity-token`, {
      stdio: ["ignore", "pipe", "ignore"],
    })
      .toString()
      .trim();
  } catch {
    return "";
  }
}

export async function fetchRunnerHealth(
  runnerUrl: string = DEFAULT_RUNNER_URL,
  headers: Record<string, string> = {},
  fetchImpl: typeof fetch = fetch
): Promise<RunnerHealthInfo> {
  const res = await fetchImpl(`${runnerUrl}/health`, {
    method: "GET",
    headers,
  });
  const text = await res.text();
  if (!res.ok) {
    throw new Error(`runner /health HTTP ${res.status}: ${text.slice(0, 300)}`);
  }
  const parsed = text ? (JSON.parse(text) as RunnerHealthInfo) : {};
  if (parsed.status && parsed.status !== "ok") {
    throw new Error(`runner /health unhealthy status='${parsed.status}'`);
  }
  return parsed;
}

export async function runnerCheckWithRetry(
  headers: Record<string, string>,
  payload: Record<string, unknown>,
  label: string,
  runnerUrl: string = DEFAULT_RUNNER_URL,
  fetchImpl: typeof fetch = fetch,
  retryDelayBaseMs = 2_000
): Promise<{ verdict?: string; detail?: string; axioms?: string[] }> {
  const maxAttempts = 4;
  for (let attempt = 1; attempt <= maxAttempts; attempt++) {
    let res: Response;
    try {
      res = await fetchImpl(`${runnerUrl}/check`, {
        method: "POST",
        headers,
        body: JSON.stringify(payload),
      });
    } catch (err) {
      if (attempt < maxAttempts && retryDelayBaseMs > 0) {
        await new Promise((r) => setTimeout(r, retryDelayBaseMs * attempt));
        continue;
      }
      throw new Error(
        `runner check network failure for ${label}: ${
          err instanceof Error ? err.message : String(err)
        }`
      );
    }
    if (res.ok) {
      return (await res.json()) as {
        verdict?: string;
        detail?: string;
        axioms?: string[];
      };
    }
    const text = await res.text();
    if (attempt < maxAttempts && (res.status === 429 || res.status >= 500)) {
      const delayMs = retryDelayBaseMs * attempt;
      if (delayMs > 0) {
        console.warn(
          `  [runner retry ${attempt}/${maxAttempts}] ${label} HTTP ${res.status}; retrying in ${delayMs}ms...`
        );
        await new Promise((r) => setTimeout(r, delayMs));
      }
      continue;
    }
    throw new Error(
      `runner check HTTP ${res.status} for ${label}: ${text.slice(0, 300)}`
    );
  }
  throw new Error(`runner check exhausted retries for ${label}`);
}

export interface TrivialityProbe {
  label: string;
  statement: string;
  proof: string;
  maxBuildSecs: number;
}

export interface ProbeBuildOptions {
  effectiveStatement: string;
  promotedDependencyModuleName?: string;
  parentImplicationStatement?: string;
}

/**
 * Fast tactic-blast & structural anti-vacuity probes executed on `shillbot-lean-runner`
 * (complementing `runFullMathlibSearchProbes` which runs full `import Mathlib` search).
 */
export function buildTrivialityProbes(
  _entry: CatalogEntry,
  options: ProbeBuildOptions
): TrivialityProbe[] {
  const {
    effectiveStatement,
    promotedDependencyModuleName,
    parentImplicationStatement,
  } = options;
  const negatedStatement = negateStatementProp(effectiveStatement);
  const depImportPrefix = promotedDependencyModuleName
    ? `import ${promotedDependencyModuleName}\n`
    : "";

  const probes: TrivialityProbe[] = [];

  // N4: Only run existential-constant vacuity probes when statementProp has `∃` + `∀` quantifier structure.
  if (hasExistentialUniversalStructure(effectiveStatement)) {
    probes.push(
      {
        label: "zero-constant-vacuity",
        statement: effectiveStatement,
        maxBuildSecs: 240,
        proof:
          `${depImportPrefix}theorem proof : statementProp := by\n` +
          `  refine ⟨0, le_rfl, fun N _ => ?_⟩\n` +
          `  simp`,
      },
      {
        label: "pointwise-ratio-shortcut",
        statement: effectiveStatement,
        maxBuildSecs: 240,
        proof:
          `${depImportPrefix}theorem proof : statementProp := by\n` +
          `  intro N hN\n` +
          `  refine ⟨0, le_rfl, ?_⟩\n` +
          `  exact le_rfl`,
      }
    );
  }

  probes.push(
    {
      label: "empty-domain-contradiction",
      statement: effectiveStatement,
      maxBuildSecs: 240,
      proof:
        `${depImportPrefix}theorem proof : statementProp := by\n` +
        `  unfold statementProp\n` +
        `  intros\n` +
        `  omega`,
    },
    {
      label: "positive-tactic-blast-triviality",
      statement: effectiveStatement,
      maxBuildSecs: 240,
      proof:
        `${depImportPrefix}import Mathlib.Tactic.NormNum\nimport Mathlib.Tactic.Ring\nimport Mathlib.Tactic.Linarith\nimport Mathlib.Tactic.Tauto\nimport Aesop\n` +
        `theorem proof : statementProp := by\n` +
        `  unfold statementProp\n` +
        `  intros\n` +
        `  first | rfl | decide | omega | norm_num | ring | linarith | nlinarith | aesop | tauto | simp`,
    },
    {
      label: "negative-tactic-blast-disproof",
      statement: negatedStatement,
      maxBuildSecs: 240,
      proof:
        `${depImportPrefix}import Mathlib.Tactic.NormNum\nimport Mathlib.Tactic.Ring\nimport Mathlib.Tactic.Linarith\nimport Mathlib.Tactic.Tauto\nimport Aesop\n` +
        `theorem proof : statementProp := by\n` +
        `  unfold statementProp statementPropOrig\n` +
        `  intro h\n` +
        `  first | exact False.elim (by omega) | norm_num at h | omega | simp at h | aesop`,
    }
  );

  if (parentImplicationStatement) {
    probes.push({
      label: "dependency-consequence-tactic-aesop",
      statement: parentImplicationStatement,
      maxBuildSecs: 240,
      proof:
        `${depImportPrefix}import Mathlib.Tactic.Linarith\nimport Aesop\n` +
        `theorem proof : statementProp := by\n` +
        `  unfold statementProp parentStatementProp childStatementProp\n` +
        `  intro hParent\n` +
        `  intros\n` +
        `  first | exact hParent | assumption | simp [hParent] | omega | linarith | aesop`,
    });
  }

  return probes;
}

export function assertValidProbeResponse(
  resp: { verdict?: string; detail?: string },
  entryName: string,
  probeLabel: string
): void {
  if (resp.verdict !== "pass" && resp.verdict !== "fail") {
    throw new Error(
      `[PRE-SEED GATE ERROR] ${entryName} (${probeLabel}): unexpected runner verdict=${JSON.stringify(
        resp.verdict
      )} detail=${resp.detail ?? ""}`
    );
  }
  const detail = String(resp.detail ?? "");
  for (const marker of MALFORMED_PROBE_DETAIL_MARKERS) {
    if (detail.includes(marker)) {
      throw new Error(
        `[MALFORMED PROBE / RESOURCE TIMEOUT FAIL-CLOSED] ${entryName} (${probeLabel}) hit '${marker}': ${detail}`
      );
    }
  }
  if (resp.verdict === "fail") {
    const trimmed = detail.trim();
    if (trimmed.length === 0) {
      throw new Error(
        `[PRE-SEED GATE FAIL-CLOSED] ${entryName} (${probeLabel}): empty 'fail' detail from runner`
      );
    }
    const lower = trimmed.toLowerCase();
    const hasValidIndicator = VALID_RUNNER_FAIL_INDICATORS.some((ind) =>
      lower.includes(ind)
    );
    if (!hasValidIndicator) {
      throw new Error(
        `[PRE-SEED GATE FAIL-CLOSED] ${entryName} (${probeLabel}): unrecognized 'fail' detail without tactic/goal failure marker: ${detail}`
      );
    }
  }
}

export interface VerifyStatementOptions {
  fetchImpl?: typeof fetch;
  runnerUrl?: string;
  runnerToken?: string;
  checkOnly?: boolean;
  leanPolicy?: LeanPolicyVersion;
  registry?: ProofRegistryManifest;
  catalogByName?: Map<string, CatalogEntry>;
  runnerHealth?: RunnerHealthInfo;
  skipSanityScript?: boolean;
  retryDelayBaseMs?: number;
  probeConcurrency?: number;
  runLocalMathlibSearch?: boolean;
  skipRunnerStage?: boolean;
  aeneasLakeRoot?: string;
  verityLakeRoot?: string;
  strictFvEnv?: boolean;
  env?: NodeJS.ProcessEnv;
}

export async function verifyStatementElaborates(
  entry: CatalogEntry,
  opts: VerifyStatementOptions = {}
): Promise<void> {
  const fetchImpl = opts.fetchImpl ?? fetch;
  const runnerUrl = opts.runnerUrl ?? DEFAULT_RUNNER_URL;
  const checkOnly = opts.checkOnly ?? true;
  const leanPolicy = opts.leanPolicy ?? entry.declaredLeanPolicy ?? 4;
  const retryDelayBaseMs = opts.retryDelayBaseMs ?? 2_000;
  const probeConcurrency = Math.max(1, opts.probeConcurrency ?? 2);

  assertOuterExistentialQuantifierOrder(entry);
  if (/^\s*open\s+Classical\b/m.test(entry.statement)) {
    throw new Error(
      `[PRE-SEED GATE FAILED] ${entry.name} contains top-level 'open Classical', which causes Lean '#print axioms' to shorten 'Classical.choice' to 'choice' and fail allow-list verification!`
    );
  }
  if (leanPolicy === 4 || entry.declaredLeanPolicy === 4) {
    assertRegistryComposableStatement(entry);
  }

  if (leanPolicy === 7 || leanPolicy === 8) {
    assertExternalPolicyStatementValid(entry, leanPolicy);
    const extLakeRoot = resolveExternalPolicyLakeRoot(leanPolicy, opts);
    const strictFv = isStrictFvEnvEnabled(opts.strictFvEnv, opts.env);
    if (extLakeRoot) {
      if (!fs.existsSync(extLakeRoot)) {
        throw new Error(
          `[EXTERNAL-POLICY GATE FAILED] ${entry.name} (Policy v${leanPolicy}): Lake root does not exist: ${extLakeRoot}`
        );
      }
      const t0 = Date.now();
      const diskPath = path.join(CATALOG_DIR, entry.kind, `${entry.name}.lean`);
      const useDisk =
        fs.existsSync(diskPath) &&
        fs.readFileSync(diskPath, "utf8") === entry.statement;
      let tmpFile: string | undefined;
      try {
        const targetPath = useDisk
          ? diskPath
          : (() => {
              tmpFile = path.join(
                os.tmpdir(),
                `swarm-ext-pol-${leanPolicy}-${Date.now()}-${Math.random()
                  .toString(16)
                  .slice(2)}.lean`
              );
              fs.writeFileSync(tmpFile, entry.statement, "utf8");
              return tmpFile;
            })();
        const res = spawnSync("lake", ["env", "lean", targetPath], {
          cwd: extLakeRoot,
          env: withElanOnPath(opts.env),
          encoding: "utf8",
          timeout: 180_000,
          maxBuffer: 8 * 1024 * 1024,
        });
        const combined = `${res.stdout ?? ""}\n${res.stderr ?? ""}`;
        if (
          res.error ||
          res.signal ||
          res.status !== 0 ||
          combined.includes("declaration uses 'sorry'") ||
          combined.includes("sorryAx")
        ) {
          const reason = res.error
            ? `error=${res.error.message}`
            : res.signal
            ? `signal=${res.signal}`
            : `exit=${res.status}`;
          throw new Error(
            `[EXTERNAL-POLICY GATE FAILED] ${
              entry.name
            } (Policy v${leanPolicy}): failed Lean 4 compilation in ${extLakeRoot} (${reason}):\n${combined.slice(
              0,
              1200
            )}`
          );
        }
        console.log(
          `  [external-policy v${leanPolicy} PASS] ${
            entry.name
          }: compiled cleanly in ${extLakeRoot} (${Date.now() - t0}ms)`
        );
      } finally {
        if (tmpFile && fs.existsSync(tmpFile)) {
          fs.unlinkSync(tmpFile);
        }
      }
    } else {
      const envVar =
        leanPolicy === 7 ? "SWARM_AENEAS_LAKE_ROOT" : "SWARM_VERITY_LAKE_ROOT";
      if (strictFv) {
        throw new Error(
          `[EXTERNAL-POLICY GATE FAILED] ${entry.name} (Policy v${leanPolicy}): ${envVar} is not set (strict FV mode refuses static-only fallback without Lean 4 compilation)`
        );
      }
      console.log(
        `  [external-policy v${leanPolicy} PASS (static)] ${entry.name}: passed size/import/token checks (skipping incompatible v4.33 SwarmProofs/runner probes; set ${envVar} for local lake compile)`
      );
    }
    return;
  }

  if (entry.sanityScriptPath && !opts.skipSanityScript) {
    execSync(`npx tsx "${entry.sanityScriptPath}"`, { stdio: "inherit" });
  }

  const registry = opts.registry ?? loadProofRegistry();
  const resolvedDep = entry.dependsOn
    ? resolveRungDependency(entry.dependsOn, registry)
    : undefined;

  let parentRaw: string | undefined;
  if (entry.dependsOn) {
    const parentEntry = opts.catalogByName?.get(entry.dependsOn);
    parentRaw =
      parentEntry?.statement ??
      (() => {
        const candidatePath = path.join(
          CATALOG_DIR,
          "open",
          `${entry.dependsOn}.lean`
        );
        return fs.existsSync(candidatePath)
          ? fs.readFileSync(candidatePath, "utf8")
          : undefined;
      })();
  }

  const shouldRunMathlibSearch =
    opts.runLocalMathlibSearch ?? opts.fetchImpl === undefined;

  if (shouldRunMathlibSearch) {
    const promotedMod =
      resolvedDep?.status === "active" ? resolvedDep.moduleName : undefined;
    const mathlibRes = runFullMathlibSearchProbes(entry, {
      promotedDependencyModuleName: promotedMod,
      parentRawStatement: parentRaw,
    });
    console.log(
      `  [mathlib-search PASS] ${entry.name}: all ${mathlibRes.probeCount} full-Mathlib probes exhausted cleanly (${mathlibRes.elapsedMs}ms)`
    );
  }

  if (opts.skipRunnerStage) {
    return;
  }

  const token = opts.runnerToken ?? getRunnerIdToken(runnerUrl);
  const headers: Record<string, string> = {
    "Content-Type": "application/json",
  };
  if (token) headers.Authorization = `Bearer ${token}`;

  const health =
    opts.runnerHealth ??
    (await fetchRunnerHealth(runnerUrl, headers, fetchImpl));

  if (!checkOnly) {
    assertSeedingAllowedForEntry(entry, leanPolicy, registry, health);
  }

  const useComposableMode = health.composable === true;
  if (
    !useComposableMode &&
    !checkOnly &&
    /\bimport\s+SwarmProofs\b/.test(entry.statement)
  ) {
    throw new Error(
      `[PRE-SEED GATE FAILED] ${entry.name} imports SwarmProofs, which requires runner composable mode when seeding`
    );
  }

  const unbakedDefs = useComposableMode
    ? findUnbakedSwarmDefsImports(
        parentRaw ? `${parentRaw}\n${entry.statement}` : entry.statement,
        health.swarm_proofs_rev
      )
    : [];
  if (unbakedDefs.length > 0 && !checkOnly) {
    throw new Error(
      `[PRE-SEED GATE FAILED] Refusing to seed ${
        entry.name
      }: runner swarm_proofs_rev=${
        health.swarm_proofs_rev
      } does not yet include ${unbakedDefs.join(
        ", "
      )}. Bump SWARM_PROOFS_REV and redeploy shillbot-lean-runner first.`
    );
  }
  const shouldInlineDefs = !useComposableMode || unbakedDefs.length > 0;
  if (useComposableMode && unbakedDefs.length > 0) {
    console.log(
      `  [pre-rollout inline] ${entry.name}: runner rev ${String(
        health.swarm_proofs_rev
      ).slice(0, 8)} lacks ${unbakedDefs.join(
        ", "
      )}; inlining locally on composable v4.33.0-rc2 for --check-only`
    );
  }

  const effectiveStatement = shouldInlineDefs
    ? inlineSwarmProofsImportsForCompat(entry.statement)
    : entry.statement;
  const mode = useComposableMode ? "composable" : "mathlib";
  const promotedDepMod =
    useComposableMode && resolvedDep?.status === "active"
      ? resolvedDep.moduleName
      : undefined;
  const importAllowlist = useComposableMode
    ? [
        "Mathlib",
        "Zeta23",
        "SwarmProofs",
        "Aesop",
        ...(promotedDepMod ? [promotedDepMod] : []),
      ]
    : ["Mathlib", "Aesop"];

  const t0 = Date.now();
  const resp = await runnerCheckWithRetry(
    headers,
    {
      statement: effectiveStatement,
      proof: "theorem proof : statementProp := True.intro",
      statement_def: "statementProp",
      entry_theorem: "proof",
      axiom_allowlist: ["propext", "Classical.choice", "Quot.sound"],
      mode,
      import_allowlist: importAllowlist,
      max_build_secs: 360,
      max_build_mem_mb: 16384,
    },
    entry.name,
    runnerUrl,
    fetchImpl,
    retryDelayBaseMs
  );
  assertValidProbeResponse(resp, entry.name, "stage-a1-elaboration");
  if (resp.verdict !== "fail") {
    throw new Error(
      `pre-seed elaboration gate FAILED for ${entry.name}: expected Stage A1 statement elaboration + Stage A2 fail, got verdict=${resp.verdict} detail=${resp.detail}`
    );
  }

  if (entry.kind === "solvable" && entry.companionProof) {
    const pJson = await runnerCheckWithRetry(
      headers,
      {
        statement: effectiveStatement,
        proof: entry.companionProof,
        statement_def: "statementProp",
        entry_theorem: "proof",
        axiom_allowlist: ["propext", "Classical.choice", "Quot.sound"],
        mode,
        import_allowlist: importAllowlist,
        max_build_secs: 180,
        max_build_mem_mb: 16384,
      },
      `${entry.name} (companion)`,
      runnerUrl,
      fetchImpl,
      retryDelayBaseMs
    );
    assertValidProbeResponse(pJson, entry.name, "companion-proof");
    if (pJson.verdict !== "pass") {
      throw new Error(
        `companion proof FAILED for solvable entry ${entry.name}: verdict=${pJson.verdict} detail=${pJson.detail}`
      );
    }
    console.log(
      `  [companion PASS] solvable/${entry.name} companion proof verified; running runner tactic probes...`
    );
  }

  const parentImplicationStatement = parentRaw
    ? buildParentImplicationStatement(
        parentRaw,
        entry.statement,
        shouldInlineDefs
      )
    : undefined;

  const probes = buildTrivialityProbes(entry, {
    effectiveStatement,
    promotedDependencyModuleName: promotedDepMod,
    parentImplicationStatement,
  });

  for (let i = 0; i < probes.length; i += probeConcurrency) {
    const batch = probes.slice(i, i + probeConcurrency);
    const results = await Promise.all(
      batch.map(async (canary) => {
        const cJson = await runnerCheckWithRetry(
          headers,
          {
            statement: canary.statement,
            proof: canary.proof,
            statement_def: "statementProp",
            entry_theorem: "proof",
            axiom_allowlist: ["propext", "Classical.choice", "Quot.sound"],
            mode,
            import_allowlist: importAllowlist,
            max_build_secs:
              leanPolicy >= 5
                ? Math.max(canary.maxBuildSecs, 360)
                : canary.maxBuildSecs,
            max_build_mem_mb: 16384,
          },
          `${entry.name} (${canary.label})`,
          runnerUrl,
          fetchImpl,
          retryDelayBaseMs
        );
        return { canary, cJson };
      })
    );
    for (const { canary, cJson } of results) {
      if (cJson.verdict === "pass") {
        assertValidProbeResponse(cJson, entry.name, canary.label);
        throw new Error(
          `[ANTI-VACUITY / TRIVIALITY GATE FAILED] ${entry.name} was solved trivially by probe '${canary.label}'! Refusing to seed.`
        );
      }
    }
    for (const { canary, cJson } of results) {
      assertValidProbeResponse(cJson, entry.name, canary.label);
    }
  }

  console.log(
    `  [runner check PASS] ${entry.name} elaborated cleanly & rejected all ${
      probes.length
    } runner probes (${Date.now() - t0}ms)`
  );
}

async function existingOpenTaskMap(
  bearer: string,
  network: string,
  fetchImpl: typeof fetch = fetch,
  apiBase: string = API_BASE
): Promise<Map<string, string>> {
  const res = (await api(
    "GET",
    `/tasks?network=${network}&state=open&limit=100`,
    bearer,
    undefined,
    fetchImpl,
    apiBase
  )) as {
    tasks?: Array<{
      task_id?: string;
      state?: string;
      campaign_topic?: string;
    }>;
  };
  const byTopic = new Map<string, string>();
  for (const t of res.tasks ?? []) {
    const st = String(t.state ?? "").toLowerCase();
    if (st === "open" && t.campaign_topic && t.task_id) {
      if (!byTopic.has(t.campaign_topic)) {
        byTopic.set(t.campaign_topic, t.task_id);
      }
    }
  }
  return byTopic;
}

export function orderCatalogParentsFirst(
  entries: CatalogEntry[]
): CatalogEntry[] {
  const byName = new Map(entries.map((e) => [e.name, e]));
  const depthMemo = new Map<string, number>();
  const visiting = new Set<string>();
  const getDepth = (entry: CatalogEntry): number => {
    const cached = depthMemo.get(entry.name);
    if (cached !== undefined) return cached;
    if (!entry.parentSlug) {
      depthMemo.set(entry.name, 0);
      return 0;
    }
    const parent = byName.get(entry.parentSlug);
    if (!parent) {
      depthMemo.set(entry.name, 1);
      return 1;
    }
    if (visiting.has(entry.name)) {
      throw new Error(
        `[SUB-BOUNTY GUARD] Cycle detected in parentSlug chain at '${entry.name}'`
      );
    }
    visiting.add(entry.name);
    const d = 1 + getDepth(parent);
    visiting.delete(entry.name);
    depthMemo.set(entry.name, d);
    return d;
  };
  return entries
    .map((entry, idx) => ({ entry, depth: getDepth(entry), idx }))
    .sort((a, b) => a.depth - b.depth || a.idx - b.idx)
    .map((x) => x.entry);
}

export interface SubBountyOverrides {
  parentTaskId?: string;
  parentSubgoalIndex?: number;
  embargoHours?: number;
  parentLinkVisibility?: "public" | "private";
}

export function resolveSubBountyCampaignFields(
  entry: CatalogEntry,
  openTaskIdByTopic: ReadonlyMap<string, string>,
  overrides: SubBountyOverrides = {}
): Record<string, unknown> {
  let parentTaskId = overrides.parentTaskId?.trim() || undefined;
  if (!parentTaskId && entry.parentSlug) {
    const parentTopic = entry.parentSlug.startsWith("catalog:")
      ? entry.parentSlug
      : `catalog:${entry.parentSlug}`;
    parentTaskId = openTaskIdByTopic.get(parentTopic);
    if (!parentTaskId) {
      throw new Error(
        `[SUB-BOUNTY GUARD] Refusing to seed child '${entry.name}': parent '${parentTopic}' has no open task on target network. Seed '${entry.parentSlug}' first or pass --parent-task-id=<id>.`
      );
    }
  }
  if (!parentTaskId) {
    return {};
  }
  const fields: Record<string, unknown> = {
    parent_task_id: parentTaskId,
  };
  const subgoalIdx =
    overrides.parentSubgoalIndex ?? entry.parentSubgoalIndex ?? undefined;
  if (subgoalIdx !== undefined) {
    fields.parent_subgoal_index = subgoalIdx;
  }
  const embargoHours = overrides.embargoHours ?? entry.embargoHours ?? 0;
  fields.embargo_hours = embargoHours;
  const visibility =
    overrides.parentLinkVisibility ?? entry.parentLinkVisibility ?? "public";
  fields.parent_link_visibility = visibility;
  return fields;
}

async function verifyReductionChainFiles(): Promise<void> {
  const chainsDir = path.join(REPO_ROOT, "proofs", "millennium-chains");
  const token = getRunnerIdToken(DEFAULT_RUNNER_URL);
  const headers: Record<string, string> = {
    "Content-Type": "application/json",
  };
  if (token) headers.Authorization = `Bearer ${token}`;

  for (const fileName of REDUCTION_CHAIN_FILES) {
    const t0 = Date.now();
    const src = fs.readFileSync(path.join(chainsDir, fileName), "utf8");
    const splitIdx = src.search(/\n(?=lemma |theorem proof\b)/);
    if (splitIdx < 0) {
      throw new Error(
        `Reduction file ${fileName} missing 'theorem proof' split`
      );
    }
    const statement = src.slice(0, splitIdx).trim();
    const proof = src.slice(splitIdx + 1).trim();
    const json = await runnerCheckWithRetry(
      headers,
      {
        statement,
        proof,
        statement_def: "statementProp",
        entry_theorem: "proof",
        axiom_allowlist: ["propext", "Classical.choice", "Quot.sound"],
        mode: "mathlib",
        import_allowlist: ["Mathlib"],
        max_build_secs: 600,
        max_build_mem_mb: 16384,
      },
      fileName
    );
    if (json.verdict !== "pass") {
      throw new Error(
        `[REDUCTION GATE FAILED] ${fileName}: verdict=${json.verdict} detail=${json.detail}`
      );
    }
    console.log(
      `  [reduction PASS] proofs/millennium-chains/${fileName} kernel-verified with 0 sorry (${
        Date.now() - t0
      }ms, axioms=${JSON.stringify(json.axioms ?? [])})`
    );
  }
}

export function parseNetworkArg(
  argv: string[] = process.argv,
  _env: NodeJS.ProcessEnv = process.env
): "mainnet" | "devnet" {
  const hasMainnetFlag = argv.includes("--mainnet");
  const eqArg = argv.find((a) => a.startsWith("--network="));
  const idx = argv.indexOf("--network");
  const explicitRaw = eqArg
    ? eqArg.slice("--network=".length).trim().toLowerCase()
    : idx >= 0 && idx + 1 < argv.length
    ? argv[idx + 1].trim().toLowerCase()
    : undefined;
  if (explicitRaw !== undefined) {
    if (explicitRaw !== "mainnet" && explicitRaw !== "devnet") {
      throw new Error(
        `Invalid --network value '${explicitRaw}'; expected 'devnet' or 'mainnet'`
      );
    }
    if (hasMainnetFlag && explicitRaw !== "mainnet") {
      throw new Error("Conflicting --mainnet and --network=devnet flags");
    }
    return explicitRaw;
  }
  if (hasMainnetFlag) {
    return "mainnet";
  }
  return "devnet";
}

export function parseLeanPolicyArg(
  argv: string[] = process.argv
): LeanPolicyVersion {
  const eqArg = argv.find((a) => a.startsWith("--lean-policy="));
  const idx = argv.indexOf("--lean-policy");
  const raw = eqArg
    ? eqArg.slice("--lean-policy=".length).trim()
    : idx >= 0 && idx + 1 < argv.length
    ? argv[idx + 1].trim()
    : undefined;
  if (!raw) return 4;
  const parsed = Number(raw);
  if (![1, 2, 3, 4, 5, 6, 7, 8].includes(parsed)) {
    throw new Error(
      `Invalid --lean-policy value '${raw}'; expected 1, 2, 3, 4, 5, 6, 7, or 8`
    );
  }
  return parsed as LeanPolicyVersion;
}

export function parseDeadlineDaysArg(argv: string[]): number {
  const eq = argv.find((a) => a.startsWith("--deadline-days="));
  const idx = argv.indexOf("--deadline-days");
  const raw = eq
    ? eq.slice("--deadline-days=".length).trim()
    : idx >= 0 && idx + 1 < argv.length
    ? argv[idx + 1].trim()
    : undefined;
  if (!raw) return 90;
  const parsed = Number(raw);
  if (!Number.isInteger(parsed) || parsed < 1 || parsed > 90) {
    throw new Error(
      `Invalid --deadline-days value '${raw}'; expected integer in 1..=90`
    );
  }
  return parsed;
}

async function main(): Promise<void> {
  if (process.argv.includes("--skip-precheck")) {
    throw new Error(
      "--skip-precheck is forbidden: every seeded statement must pass the triviality & elaboration gate"
    );
  }
  const parsedNetwork = parseNetworkArg(process.argv, process.env);
  const isMainnet = parsedNetwork === "mainnet";
  const checkOnly = process.argv.includes("--check-only");
  const strictFvEnv =
    process.argv.includes("--strict-fv-env") || isStrictFvEnvEnabled();
  const requireSigned = process.argv.includes("--require-signed");
  const allowVerifiedFrontierBenchmark = process.argv.includes(
    "--allow-verified-frontier-benchmark"
  );
  const mathlibOnly = process.argv.includes("--mathlib-only");
  const runnerOnly = process.argv.includes("--runner-only");
  const isLadder = process.argv.includes("--ladder");
  const isChains = process.argv.includes("--chains");
  const taskArg = process.argv.find((a) => a.startsWith("--tasks="));
  const challengeWindowOverrideRaw = process.argv
    .find((a) => a.startsWith("--challenge-window-override="))
    ?.replace("--challenge-window-override=", "")
    .trim();
  const challengeWindowOverrideArg =
    challengeWindowOverrideRaw !== undefined &&
    challengeWindowOverrideRaw !== ""
      ? Number(challengeWindowOverrideRaw)
      : undefined;
  const reservedForWalletArg = process.argv
    .find((a) => a.startsWith("--reserved-for-wallet="))
    ?.replace("--reserved-for-wallet=", "")
    .trim();
  const parentTaskIdArg = process.argv
    .find((a) => a.startsWith("--parent-task-id="))
    ?.replace("--parent-task-id=", "")
    .trim();
  const parentSubgoalIndexRaw = process.argv
    .find((a) => a.startsWith("--parent-subgoal-index="))
    ?.replace("--parent-subgoal-index=", "")
    .trim();
  const parentSubgoalIndexArg =
    parentSubgoalIndexRaw !== undefined && parentSubgoalIndexRaw !== ""
      ? Number(parentSubgoalIndexRaw)
      : undefined;
  const embargoHoursRaw = process.argv
    .find((a) => a.startsWith("--embargo-hours="))
    ?.replace("--embargo-hours=", "")
    .trim();
  const embargoHoursArg =
    embargoHoursRaw !== undefined && embargoHoursRaw !== ""
      ? Number(embargoHoursRaw)
      : undefined;
  const parentLinkVisibilityRaw = process.argv
    .find((a) => a.startsWith("--parent-link-visibility="))
    ?.replace("--parent-link-visibility=", "")
    .trim();
  const parentLinkVisibilityArg =
    parentLinkVisibilityRaw === "public" ||
    parentLinkVisibilityRaw === "private"
      ? parentLinkVisibilityRaw
      : undefined;
  const network = parsedNetwork;
  const hasExplicitLeanPolicyArg =
    process.argv.some((a) => a.startsWith("--lean-policy=")) ||
    process.argv.includes("--lean-policy");
  const leanPolicy = parseLeanPolicyArg(process.argv);
  const deadlineDays = parseDeadlineDaysArg(process.argv);

  if ((mathlibOnly || runnerOnly) && !checkOnly) {
    throw new Error(
      "--mathlib-only and --runner-only are only permitted with --check-only"
    );
  }

  const allLoaded = loadCatalog(isLadder || Boolean(taskArg));
  const catalogByName = new Map(allLoaded.map((e) => [e.name, e]));
  let catalog = allLoaded;

  const isMillenniumOnly =
    process.argv.includes("--millennium") ||
    process.argv.includes("--new") ||
    (isMainnet &&
      !process.argv.includes("--all-open") &&
      !isLadder &&
      !isChains &&
      !taskArg);

  if (taskArg) {
    const allowed = new Set(
      taskArg
        .replace("--tasks=", "")
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean)
    );
    catalog = catalog.filter((e) => allowed.has(e.name));
    if (catalog.length !== allowed.size) {
      const found = new Set(catalog.map((e) => e.name));
      const missing = [...allowed].filter((n) => !found.has(n));
      throw new Error(`Unknown --tasks entry(s): ${missing.join(", ")}`);
    }
  } else if (isChains) {
    catalog = catalog.filter((e) => e.program === "millennium-chains");
  } else if (isLadder) {
    catalog = catalog.filter((e) => e.program === "lemma-ladder");
  } else if (isMillenniumOnly) {
    catalog = catalog.filter((e) => e.program === "millennium-rh-weil-gram");
  }

  const registry = loadProofRegistry();
  const mainnetPolicy = loadMainnetPolicy();

  if (isMainnet && !taskArg) {
    const skippedRh = catalog
      .filter((e) => RETIRED_RH_SLUGS.has(e.name))
      .map((e) => e.name);
    if (skippedRh.length > 0) {
      console.log(
        `excluding ${
          skippedRh.length
        } retired post-Alpöge RH slug(s) from default mainnet seeding: ${skippedRh.join(
          ", "
        )}`
      );
      catalog = catalog.filter((e) => !RETIRED_RH_SLUGS.has(e.name));
    }
    const skippedBench = catalog
      .filter(
        (e) =>
          mainnetPolicy.entries[e.name]?.status ===
          "verified-frontier-benchmark"
      )
      .map((e) => e.name);
    if (skippedBench.length > 0) {
      console.log(
        `excluding ${
          skippedBench.length
        } verified-frontier-benchmark slug(s) from default mainnet seeding (pass --tasks=... --allow-verified-frontier-benchmark to opt in): ${skippedBench.join(
          ", "
        )}`
      );
      catalog = catalog.filter(
        (e) =>
          mainnetPolicy.entries[e.name]?.status !==
          "verified-frontier-benchmark"
      );
    }
  }

  console.log(
    `catalog: ${catalog.length} statements (${catalog
      .map((e) => e.name)
      .join(", ")})`
  );

  const resolveEntryLeanPolicy = (entry: CatalogEntry): LeanPolicyVersion =>
    hasExplicitLeanPolicyArg
      ? leanPolicy
      : entry.declaredLeanPolicy ?? leanPolicy;

  const escrowArg = process.argv.find((a) =>
    a.startsWith("--escrow-lamports=")
  );
  const escrowLamports = escrowArg
    ? Number(escrowArg.replace("--escrow-lamports=", "").trim())
    : Number(ESCROW.toString());

  const bountyScope = isMainnet ? loadBountyScope() : undefined;
  if (isMainnet && bountyScope) {
    for (const entry of catalog) {
      assertBountyScopeEligibleForMainnet(entry, bountyScope, {
        leanPolicy: resolveEntryLeanPolicy(entry),
      });
    }
  }

  if (checkOnly && mathlibOnly) {
    for (const entry of catalog) {
      const policyEntry = mainnetPolicy.entries[entry.name];
      if (policyEntry?.nonvacuous_witness) {
        verifyNonVacuousWitness(entry, policyEntry, { strictFvEnv });
      }
      await verifyStatementElaborates(entry, {
        checkOnly: true,
        leanPolicy: resolveEntryLeanPolicy(entry),
        registry,
        catalogByName,
        runLocalMathlibSearch: true,
        skipRunnerStage: true,
        strictFvEnv,
      });
    }
    console.log(
      `\n[mathlib-only check PASS] All ${catalog.length} statements passed full-Mathlib search gate.`
    );
    return;
  }

  if (isMainnet) {
    const settledIndex = await fetchSettledMainnetIndex(network);
    for (const entry of catalog) {
      const entryEscrow = escrowArg
        ? escrowLamports
        : entry.defaultEscrowLamports ?? escrowLamports;
      const policyEntry = assertMainnetEntryAllowed(entry, mainnetPolicy, {
        requireRedteam: true,
        requireSignedAttestation: !checkOnly || requireSigned,
        allowVerifiedFrontierBenchmark,
        escrowLamports: entryEscrow,
        bountyScope,
        leanPolicy: resolveEntryLeanPolicy(entry),
      });
      assertNotPreviouslySettled(entry, settledIndex, registry);
      if (!runnerOnly) {
        verifyNonVacuousWitness(entry, policyEntry, { strictFvEnv });
      }
    }
  }

  const needsV433Runner =
    !checkOnly ||
    catalog.some((e) => {
      const pol = resolveEntryLeanPolicy(e);
      return pol !== 7 && pol !== 8;
    });
  const runnerToken = needsV433Runner
    ? getRunnerIdToken(DEFAULT_RUNNER_URL)
    : undefined;
  const runnerHeaders: Record<string, string> = {
    "Content-Type": "application/json",
  };
  if (runnerToken) runnerHeaders.Authorization = `Bearer ${runnerToken}`;
  const runnerHealth: RunnerHealthInfo = needsV433Runner
    ? await fetchRunnerHealth(DEFAULT_RUNNER_URL, runnerHeaders)
    : { status: "external-policy-only", composable: false };

  if (checkOnly) {
    if (isChains && !runnerOnly) {
      await verifyReductionChainFiles();
    }
    for (const entry of catalog) {
      if (!runnerOnly && !isMainnet) {
        const policyEntry = mainnetPolicy.entries[entry.name];
        if (policyEntry?.nonvacuous_witness) {
          verifyNonVacuousWitness(entry, policyEntry, { strictFvEnv });
        }
      }
      await verifyStatementElaborates(entry, {
        checkOnly: true,
        leanPolicy: resolveEntryLeanPolicy(entry),
        registry,
        catalogByName,
        runnerHealth,
        runnerToken,
        runLocalMathlibSearch: !runnerOnly,
        skipRunnerStage: false,
        strictFvEnv,
      });
    }
    console.log(
      `\n[check-only PASS] All ${catalog.length} statements passed elaboration & anti-vacuity/triviality gate.`
    );
    return;
  }

  for (const entry of catalog) {
    assertSeedingAllowedForEntry(
      entry,
      resolveEntryLeanPolicy(entry),
      registry,
      runnerHealth
    );
  }

  const rpcUrl = getRpcUrl(isMainnet);
  const conn = new Connection(rpcUrl, "confirmed");
  await assertClusterAndWalletGuard({
    connection: conn,
    expectedNetwork: network,
  });

  const authority = loadKeypair("id.json");
  const clientPk = authority.publicKey.toBase58();
  const bearer = await new WalletTokenManager({
    signer: fromSolanaKeypair(authority),
  }).authenticate();

  const bal = await conn.getBalance(authority.publicKey, "confirmed");
  console.log(`network: ${network}`);
  console.log(`RPC:     ${rpcUrl.replace(/api-key=[^&]+/, "api-key=***")}`);
  console.log(`API:     ${API_BASE}`);
  console.log(
    `wallet:  ${clientPk} (${(bal / LAMPORTS_PER_SOL).toFixed(4)} SOL)`
  );
  console.log(
    `escrow:  ${escrowLamports} lamports (${(
      escrowLamports / LAMPORTS_PER_SOL
    ).toFixed(4)} SOL)`
  );
  console.log(`deadline: ${deadlineDays}d`);
  if (reservedForWalletArg) {
    console.log(`reserved_for_wallet: ${reservedForWalletArg}`);
  }

  const totalEscrowNeeded = catalog.reduce(
    (acc, e) =>
      acc +
      (escrowArg
        ? escrowLamports
        : isMainnet
        ? e.defaultEscrowLamports ?? escrowLamports
        : escrowLamports),
    0
  );
  const minLamports = totalEscrowNeeded + 5_000_000;
  if (bal < minLamports) {
    throw new Error(
      `Insufficient balance on ${network}: have ${(
        bal / LAMPORTS_PER_SOL
      ).toFixed(4)} SOL, need ${(minLamports / LAMPORTS_PER_SOL).toFixed(
        4
      )} SOL`
    );
  }

  const forceReseed = process.argv.includes("--force");
  console.log(`lean_policy: ${leanPolicy}`);
  const openTaskIdByTopic = await existingOpenTaskMap(bearer, network);
  const already = forceReseed
    ? new Set<string>()
    : new Set<string>(openTaskIdByTopic.keys());
  const orderedCatalog = orderCatalogParentsFirst(catalog);
  let created = 0;
  let skipped = 0;

  for (const entry of orderedCatalog) {
    const entryLeanPolicy = resolveEntryLeanPolicy(entry);
    const entryEscrow = escrowArg
      ? escrowLamports
      : isMainnet
      ? entry.defaultEscrowLamports ?? escrowLamports
      : escrowLamports;
    const topic = `catalog:${entry.name}`;
    if (already.has(topic)) {
      console.log(`  skip (open task exists): ${topic}`);
      skipped++;
      continue;
    }
    const resolvedDep = assertSeedingAllowedForEntry(
      entry,
      entryLeanPolicy,
      registry,
      runnerHealth
    );
    await verifyStatementElaborates(entry, {
      checkOnly: false,
      leanPolicy: entryLeanPolicy,
      registry,
      catalogByName,
      runnerHealth,
      runnerToken,
      runLocalMathlibSearch: true,
      strictFvEnv,
    });
    const subBountyFields = resolveSubBountyCampaignFields(
      entry,
      openTaskIdByTopic,
      {
        parentTaskId: parentTaskIdArg,
        parentSubgoalIndex: parentSubgoalIndexArg,
        embargoHours: embargoHoursArg,
        parentLinkVisibility: parentLinkVisibilityArg,
      }
    );
    const campPayload: Record<string, unknown> = {
      brief: {
        topic,
        brand_voice: "rigorous",
        cta: entry.customCta ?? `Prove: ${entry.name} (${entry.kind})`,
        utm_link: "https://swarm.tips",
      },
      budget_lamports: entryEscrow,
      platform: LEAN_PROOF_PLATFORM,
      statement_lean: entry.statement,
      lean_policy: entryLeanPolicy,
      deadline_days: deadlineDays,
      ...subBountyFields,
    };
    if (entry.disproofEmbargoHours !== undefined) {
      campPayload.disproof_embargo_hours = entry.disproofEmbargoHours;
    }
    if (
      challengeWindowOverrideArg !== undefined &&
      Number.isInteger(challengeWindowOverrideArg) &&
      challengeWindowOverrideArg >= 0
    ) {
      campPayload.challenge_window_override = challengeWindowOverrideArg;
    }
    if (resolvedDep?.moduleId) {
      campPayload.lean_dependencies = [resolvedDep.moduleId];
    }
    if (isMainnet) {
      const policyEntry = mainnetPolicy.entries[entry.name];
      if (!policyEntry?.signed_attestation) {
        throw new Error(
          `[POLICY ATTESTATION GUARD] Missing CI-signed signed_attestation for '${entry.name}'. Merge to 'main' and run '.github/workflows/sign-mainnet-lean-policy.yml' first.`
        );
      }
      campPayload.policy_attestation = policyEntry.signed_attestation;
    }
    const camp = await api(
      "POST",
      `/campaigns?network=${network}`,
      bearer,
      campPayload
    );
    const campaignId = camp.campaign_id as string;

    const fundBody: Record<string, unknown> = { amount_lamports: entryEscrow };
    if (reservedForWalletArg) {
      fundBody.reserved_for_wallet = reservedForWalletArg;
    }
    const fund = await api(
      "POST",
      `/campaigns/${campaignId}/fund?network=${network}`,
      bearer,
      fundBody
    );
    const unsigned = fund.transaction as string;
    const signed = verifyAndSignCreateBase64(unsigned, authority, {
      network: isMainnet ? "mainnet" : "devnet",
      taskPda: typeof fund.task_pda === "string" ? fund.task_pda : undefined,
      escrowLamports: entryEscrow,
    });
    const sig = await broadcast(conn, signed);
    await api(
      "POST",
      `/tasks/${fund.task_id}/confirm?network=${network}`,
      bearer,
      {
        tx_signature: sig,
        action: "create",
        task_pda: fund.task_pda,
        escrow_lamports: entryEscrow,
      }
    );
    const taskDoc = await api(
      "GET",
      `/tasks/${encodeURIComponent(String(fund.task_id))}?network=${network}`,
      bearer
    );
    if (String(taskDoc.escrow_lamports) !== String(entryEscrow)) {
      throw new Error(
        `[escrow parity failed] task ${
          fund.task_id
        }: expected escrow_lamports="${entryEscrow}", got ${JSON.stringify(
          taskDoc.escrow_lamports
        )}`
      );
    }
    if (
      typeof taskDoc.estimated_payment_lamports !== "number" ||
      taskDoc.estimated_payment_lamports <= 0 ||
      taskDoc.estimated_payment_lamports > entryEscrow
    ) {
      throw new Error(
        `[escrow parity failed] task ${
          fund.task_id
        }: estimated_payment_lamports=${JSON.stringify(
          taskDoc.estimated_payment_lamports
        )} must be in (0, ${entryEscrow}]`
      );
    }
    openTaskIdByTopic.set(topic, String(fund.task_id));
    const parentNote = subBountyFields.parent_task_id
      ? ` [parent=${String(subBountyFields.parent_task_id)} vis=${String(
          subBountyFields.parent_link_visibility
        )} embargo=${String(subBountyFields.embargo_hours)}h]`
      : "";
    console.log(
      `  [${network}] seeded ${entry.kind}/${entry.name} (${(
        entryEscrow / LAMPORTS_PER_SOL
      ).toFixed(4)} SOL)${parentNote} -> campaign ${campaignId} task ${
        fund.task_id
      } pda ${fund.task_pda} (tx ${sig})`
    );
    created++;
  }

  console.log(`\nseed complete: ${created} created, ${skipped} skipped`);
}

const isDirectRun =
  process.argv[1]?.endsWith("seed-lean-catalog.ts") ||
  process.argv[1]?.endsWith("seed-lean-catalog");

if (isDirectRun) {
  main().catch((e) => {
    console.error(e);
    process.exit(1);
  });
}
