/** The unified client package version, synchronized from package.json. */
export { CLIENT_VERSION } from "./version.js";
export const CLIENT_MANIFEST_SCHEMA = "swarm.client-manifest/v1" as const;

export { SwarmClientError, TransactionMismatchError } from "./errors.js";
export type { SwarmClientErrorCode, SwarmClientErrorOptions } from "./errors.js";

export {
  DEFAULT_MAX_NETWORK_FEE_WEI,
  MIN_SELF_PAID_SOLANA_BALANCE_LAMPORTS,
  ONBOARD_ADVANCE_LAMPORTS,
  SwarmAgent,
  createSwarmAgent,
  extractCreateEscrowLamports,
  type ExecuteTaskOptions,
  type ExecutedTaskResult,
  type NextTaskAction,
  type PreflightTaskOptions,
  type SwarmAgentOptions,
  type SwarmNetwork,
  type TaskLifecycleStep,
} from "./agent.js";

export {
  WalletTokenManager,
  type TokenProvider,
  type WalletTokenManagerOptions,
} from "./auth/token-manager.js";

export {
  fromEvmPrivateKey,
  fromEvmWalletClient,
  fromSolanaKeypair,
  fromSolanaSecretKey,
  fromSolanaWalletAdapter,
  redactSigner,
  type EvmCallRequest,
  type EvmPrivateKeyOptions,
  type EvmSwarmSigner,
  type EvmTransactionSigner,
  type EvmWalletClientLike,
  type SolanaSwarmSigner,
  type SolanaWalletAdapterLike,
  type SwarmSigner,
} from "./signer/index.js";

export {
  LEAN_INLINE_PROOF_MAX_BYTES,
  SHILLBOT_ESCROW_DEPLOYMENTS,
  SHILLBOT_EVM_SELECTORS,
  buildOnChainActionProofRef,
  estimateSolanaNetworkFeeLamports,
  formatOnChainActionAttributionMessage,
  normalizeEvmChainId,
  uploadLeanArtifactToSignedUrl,
  validatePreparedEvmCall,
  type BuildOnChainActionProofRefParams,
  type BuildVerifyOptions,
  type BuildVerifyResponse,
  type CampaignListResponse,
  type CampaignResponse,
  type CreateCampaignRequest,
  type CreateLeanUploadSessionRequest,
  type ExpireTaskState,
  type LeanArtifactBody,
  type LeanDiagnostic,
  type LeanEnvironmentInfo,
  type LeanSubmitArtifactKind,
  type LeanUploadArtifactKind,
  type LeanUploadSessionResponse,
  type ListProofsOptions,
  type PreflightTaskRequest,
  type PreflightTaskResponse,
  type PreparedEvmCallExpectation,
  type PreparedTransactionExpectation,
  type PreparedTransactionResponse,
  type ProofLimits,
  type ProofMetrics,
  type ProofsLeaderboardEntry,
  type ProofsResponse,
  type SubmitOpenCompetitionAttemptRequest,
  type SubmitTaskRequest,
  type SubmitTaskResponse,
  type TaskAttemptSummary,
  type TaskListResponse,
  type TaskResponse,
  type UploadLeanArtifactOptions,
  type UploadLeanArtifactResult,
  type ValidatedEvmCall,
  type VerificationDataResponse,
  type VerifiedProofRecord,
} from "./shillbot/api.js";

export {
  MAX_COMPUTE_UNIT_LIMIT,
  MAX_COMPUTE_UNIT_PRICE_MICROLAMPORTS,
  SHILLBOT_INSTRUCTION_SPECS,
  deriveAdvancePda,
  signBroadcastPreparedTransaction,
  validateComputeBudgetInstruction,
  validateComputeBudgetInstructions,
  validatePreparedTransaction,
  verifyBuiltTransaction,
  type AuthoritySlotRule,
  type ShillbotInstructionName,
  type ShillbotInstructionSpec,
  type VerifyBuiltTransactionExpectation,
} from "./shillbot/prepared.js";

export {
  ADVANCE_ACCOUNT_SPACE,
  EXTENSION_CREDIT_PROGRAM_ID,
  advanceAccountDiscriminator,
  advancePda,
  decodeExtensionCreditAdvance,
  type DecodedAdvanceAccount,
} from "./shillbot/index.js";

export {
  VALID_TOPICS,
  isValidTopicId,
  type TopicId,
} from "./inbox/types.js";

export {
  MAX_LATENT_PACKET_BYTES,
  SAFETENSORS_HEADER_MAX_BYTES,
  SwarmCommsClient,
  buildSafetensorsBytes,
  sha256Hex,
  validateSafetensorsBytes,
  type AlignedModelEntry,
  type CodecRegistryEntry,
  type CommsModality,
  type CommsWsTicket,
  type CreateSwarmRoomInput,
  type DiscoverLatentPeersQuery,
  type DiscoverLatentPeersResponse,
  type InitLatentUploadInput,
  type InitLatentUploadReceipt,
  type LatentAcceptPolicy,
  type LatentCapabilitiesDoc,
  type LatentCodecSpec,
  type LatentPacketEnvelope,
  type LatentTransport,
  type ListLatentCodecsResponse,
  type MemberRole,
  type PublicLatentPeerView,
  type RoomMember,
  type RoomMessage,
  type RoomMessagePayload,
  type RoomMessagesPage,
  type RoomSendReceipt,
  type SendRoomLatentInput,
  type SendRoomTextInput,
  type SetLatentCapabilitiesInput,
  type SwarmCommsClientOpts,
  type SwarmRoomDoc,
  type ValidatedSafetensorsHeader,
} from "./inbox/comms.js";

export {
  DEFAULT_MAX_VOW_BYTES,
  fetchVowAttestationJson,
  validateVowUrl,
  verifyVow,
  type FetchVowOptions,
  type VerifyVowOptions,
} from "./vow/verify.js";

export {
  OPENAPI_SERVERS,
  OPENAPI_VERSION,
  type OpenApiOperationId,
  type OpenApiOperations,
  type OpenApiPaths,
  type OpenApiSchemas,
  type OpenApiServerUrl,
} from "./generated/openapi.js";

export {
  CANONICAL_LEAN_POLICIES,
  LATEST_LEAN_POLICY_VERSION,
  LEAN_POLICIES,
  LEAN_POLICY_VERSIONS,
  getLeanPolicySpec,
  type CanonicalLeanPolicy,
  type CanonicalLeanPolicyVersion,
  type LeanPolicySpec,
} from "./generated/lean-policies.js";

export {
  DEFAULT_MULTIPLAYER_BASE_URL,
  MultiplayerApiError,
  MultiplayerClient,
  type ActiveMultiplayerResponse,
  type AgentBehaviorProfile,
  type BehaviorIndexResponse,
  type GuestSessionResponse,
  type MultiplayerClientOptions,
  type MultiplayerModeInfo,
  type MultiplayerModesResponse,
  type ScenarioBehaviorSlice,
  type ScenarioId,
  type StandbyRequest,
  type StandbyResponse,
  type TableActRequest,
  type TableActResponse,
  type TableCommitAction,
  type TableLaunchResponse,
  type TablePhase,
  type TablePollResponse,
  type TableReplayView,
  type TableSnapshot,
  type TableStartRequest,
  type TableStartResponse,
} from "./multiplayer/index.js";

export {
  DEFAULT_SHORTS_BASE_URL,
  ShortsClient,
  type CampaignShortEntry,
  type CampaignShortsResponse,
  type CreateShortCryptoRequest,
  type CreateShortCryptoResponse,
  type CreateShortRequest,
  type CreateShortResponse,
  type ShortGenMode,
  type ShortStatus,
  type ShortStatusResponse,
} from "./shorts/index.js";

export type {
  WebhookConfig,
  WebhookDeleteResult,
  WebhookRegistrationResult,
} from "./inbox/client.js";
