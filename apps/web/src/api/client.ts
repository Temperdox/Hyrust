// Typed client for /api/v1. The types are generated from hyrust-api-types.
import type { QualityStats } from "./bindings/QualityStats";
import type { Game } from "./bindings/Game";
import type { GameBody } from "./bindings/GameBody";
import type { GameList } from "./bindings/GameList";
import type { GameSearch } from "./bindings/GameSearch";
import type { GameTag } from "./bindings/GameTag";
import type { GameFolder } from "./bindings/GameFolder";
import type { GameVaultImport } from "./bindings/GameVaultImport";
import type { GameVaultImportBody } from "./bindings/GameVaultImportBody";
import type { GamePictureBody } from "./bindings/GamePictureBody";
import type { GameFromUrl } from "./bindings/GameFromUrl";
import type { GameFromUrlBody } from "./bindings/GameFromUrlBody";
import type { NexusSettings } from "./bindings/NexusSettings";
import type { NexusTask } from "./bindings/NexusTask";
import type { NexusTasks } from "./bindings/NexusTasks";
import type { CustomRole } from "./bindings/CustomRole";
import type { RolesInfo } from "./bindings/RolesInfo";
import type { ServerLog } from "./bindings/ServerLog";
import type { AuditEntry } from "./bindings/AuditEntry";
import type { ReportUser } from "./bindings/ReportUser";
import type { ReportedPost } from "./bindings/ReportedPost";
import type { ResolveReportsBody } from "./bindings/ResolveReportsBody";
import type { AffectedResponse } from "./bindings/AffectedResponse";
import type { SourceTags } from "./bindings/SourceTags";
import type { SourceTagsApplied } from "./bindings/SourceTagsApplied";
import type { SourceTagsMissing } from "./bindings/SourceTagsMissing";
import type { BackupEntry } from "./bindings/BackupEntry";
import type { BackupSettingsBody } from "./bindings/BackupSettingsBody";
import type { BackupStatus } from "./bindings/BackupStatus";
import type { RecoverScan } from "./bindings/RecoverScan";
import type { MatchResponse } from "./bindings/MatchResponse";
import type { AutocompleteHit } from "./bindings/AutocompleteHit";
import type { CreateJobBody } from "./bindings/CreateJobBody";
import type { DeletedResponse } from "./bindings/DeletedResponse";
import type { DownloadersInfo } from "./bindings/DownloadersInfo";
import type { ImportDownloadersResponse } from "./bindings/ImportDownloadersResponse";
import type { JobInfo } from "./bindings/JobInfo";
import type { JobItemStatus } from "./bindings/JobItemStatus";
import type { JobItemsResponse } from "./bindings/JobItemsResponse";
import type { JobLogLineInfo } from "./bindings/JobLogLineInfo";
import type { BlockInfo } from "./bindings/BlockInfo";
import type { Blocked } from "./bindings/Blocked";
import type { NewBlock } from "./bindings/NewBlock";
import type { ErrorResponse } from "./bindings/ErrorResponse";
import type { FileDetail } from "./bindings/FileDetail";
import type { LibraryStats } from "./bindings/LibraryStats";
import type { PurgeReport } from "./bindings/PurgeReport";
import type { SearchRequest } from "./bindings/SearchRequest";
import type { SearchResponse } from "./bindings/SearchResponse";
import type { ServiceInfo } from "./bindings/ServiceInfo";
import type { SimilarHit } from "./bindings/SimilarHit";
import type { SubRequestDecision } from "./bindings/SubRequestDecision";
import type { SubRequestInfo } from "./bindings/SubRequestInfo";
import type { SubscriptionBody } from "./bindings/SubscriptionBody";
import type { SubscriptionInfo } from "./bindings/SubscriptionInfo";
import type { TagCount } from "./bindings/TagCount";
import type { TagRules } from "./bindings/TagRules";
import type { TagRulesBody } from "./bindings/TagRulesBody";
import type { TagEditResponse } from "./bindings/TagEditResponse";
import type { TagsBatchBody } from "./bindings/TagsBatchBody";
import type { UploadResponse } from "./bindings/UploadResponse";
import type { VerifyResponse } from "./bindings/VerifyResponse";
import type { FileSummary } from "./bindings/FileSummary";
import type { SummariesBody } from "./bindings/SummariesBody";
import type { AccessKeyInfo } from "./bindings/AccessKeyInfo";
import type { DaemonStatus } from "./bindings/DaemonStatus";
import type { DuplicateDecisionBody } from "./bindings/DuplicateDecisionBody";
import type { BatchPolicy } from "./bindings/BatchPolicy";
import type { NoticeBody } from "./bindings/NoticeBody";
import type { NoticeInfo } from "./bindings/NoticeInfo";
import type { BatchResult } from "./bindings/BatchResult";
import type { DuplicatePairsResponse } from "./bindings/DuplicatePairsResponse";
import type { DuplicateSearchResponse } from "./bindings/DuplicateSearchResponse";
import type { DuplicateStats } from "./bindings/DuplicateStats";
import type { FileRelationships } from "./bindings/FileRelationships";
import type { NoteInfo } from "./bindings/NoteInfo";
import type { RatingValue } from "./bindings/RatingValue";
import type { ContentRules } from "./bindings/ContentRules";
import type { TaggingRules } from "./bindings/TaggingRules";
import type { ClearAiTagsBody } from "./bindings/ClearAiTagsBody";
import type { ClearAiTagsResponse } from "./bindings/ClearAiTagsResponse";
import type { Role } from "./bindings/Role";
import type { CreateKeyBody } from "./bindings/CreateKeyBody";
import type { CookiesBody } from "./bindings/CookiesBody";
import type { DomainCookie } from "./bindings/DomainCookie";
import type { NetworkInfo } from "./bindings/NetworkInfo";
import type { NetworkSettings } from "./bindings/NetworkSettings";
import type { RouteTest } from "./bindings/RouteTest";
import type { SolverTest } from "./bindings/SolverTest";
import type { CreateKeyResponse } from "./bindings/CreateKeyResponse";
import type { RevokeResponse } from "./bindings/RevokeResponse";
import type { VersionInfo } from "./bindings/VersionInfo";
import type { Ports } from "./bindings/Ports";
import type { PageInfo } from "./bindings/PageInfo";
import type { PageBody } from "./bindings/PageBody";
import type { PageFilesResponse } from "./bindings/PageFilesResponse";
import type { LibraryActivity } from "./bindings/LibraryActivity";
import type { ArrangeResponse } from "./bindings/ArrangeResponse";
import type { Place } from "./bindings/Place";
import type { AccountSettings } from "./bindings/AccountSettings";
import type { InviteInfo } from "./bindings/InviteInfo";
import type { NewInvite } from "./bindings/NewInvite";
import type { SignupOutcome } from "./bindings/SignupOutcome";
import type { UserInfo } from "./bindings/UserInfo";
import type { IdentitySettings } from "./bindings/IdentitySettings";
import type { SetupStatus } from "./bindings/SetupStatus";
import type { SetupTask } from "./bindings/SetupTask";
import type { FolderListing } from "./bindings/FolderListing";
import type { HydrusCheck } from "./bindings/HydrusCheck";

/** What the sign-in page may know (no secrets). */
export interface AuthConfig {
  guest_browse: boolean;
  signup_open: boolean;
  signup_approval: boolean;
  signup_invites: boolean;
  signup_enabled: boolean;
  has_owner: boolean;
  /** Single sign-on through OpenID Connect, when the owner set it up. */
  oidc: { enabled: boolean; label?: string };
}

/** Who the caller is: a signed-in account, a key, a guest, or local (--no-auth). */
export interface Me {
  kind: "session" | "key" | "guest" | "local";
  name: string;
  role: Role;
  permissions: string[];
  user: UserInfo | null;
}

/** Session tokens start with this; access keys are plain hex. */
export const SESSION_PREFIX = "hys_";

export interface Connection {
  /** Daemon origin, e.g. http://nas:8787. Empty means the page's own origin. */
  server: string;
  /** Access key; empty when the daemon runs with --no-auth. */
  key: string;
}

export class ApiError extends Error {
  constructor(
    public status: number,
    message: string,
    /// Set when the answer was "you are kicked or banned".
    public blocked?: Blocked,
  ) {
    super(message);
  }
}

/// Called whenever the server answers that this person is kicked or
/// banned, whatever was asked: the app shows it in place of everything.
let onBlocked: ((b: Blocked) => void) | null = null;
export function listenForBlocked(f: ((b: Blocked) => void) | null) {
  onBlocked = f;
}

const STORAGE_KEY = "hyrust.connection";

export function loadConnection(): Connection | null {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    return raw ? (JSON.parse(raw) as Connection) : null;
  } catch {
    return null;
  }
}

export function saveConnection(conn: Connection | null) {
  try {
    if (conn) localStorage.setItem(STORAGE_KEY, JSON.stringify(conn));
    else localStorage.removeItem(STORAGE_KEY);
  } catch {
    // storage unavailable: the session still works, it just will not persist
  }
}

type Params = Record<string, string | number | boolean | string[] | undefined>;

export class Client {
  constructor(public readonly conn: Connection) {}

  private base(): string {
    return `${this.conn.server.replace(/\/+$/, "")}/api/v1`;
  }

  private headers(): Record<string, string> {
    const h: Record<string, string> = {};
    if (this.conn.key) h["Authorization"] = `Bearer ${this.conn.key}`;
    return h;
  }

  private async request<T>(method: string, path: string, body?: unknown, params?: Params): Promise<T> {
    const url = new URL(this.base() + path, window.location.origin);
    if (params) {
      for (const [k, v] of Object.entries(params)) {
        if (v === undefined) continue;
        if (Array.isArray(v)) v.forEach((x) => url.searchParams.append(k, x));
        else url.searchParams.set(k, String(v));
      }
    }
    const headers = this.headers();
    const init: RequestInit = { method, headers };
    if (body instanceof Blob) {
      init.body = body;
    } else if (body !== undefined) {
      init.body = JSON.stringify(body);
      headers["Content-Type"] = "application/json";
    }
    const res = await fetch(url.toString(), init);
    if (!res.ok) {
      let message = res.statusText;
      let blocked: Blocked | undefined;
      try {
        const err = (await res.json()) as ErrorResponse & { blocked?: Blocked };
        message = err.error;
        blocked = err.blocked;
      } catch {
        // not json
      }
      if (blocked) onBlocked?.(blocked);
      throw new ApiError(res.status, message, blocked);
    }
    // 204 No Content (sign-out, removals) has no body to read
    if (res.status === 204) return undefined as T;
    return (await res.json()) as T;
  }

  /** URL usable in <img>/<video>; carries the key as a query parameter. */
  private mediaUrl(path: string): string {
    const url = new URL(this.base() + path, window.location.origin);
    if (this.conn.key) url.searchParams.set("access_key", this.conn.key);
    return url.toString();
  }

  version() {
    return this.request<VersionInfo>("GET", "/version");
  }
  ports() {
    return this.request<Ports>("GET", "/ports");
  }
  verify() {
    return this.request<VerifyResponse>("GET", "/verify");
  }
  stats() {
    return this.request<LibraryStats>("GET", "/stats");
  }
  services() {
    return this.request<ServiceInfo[]>("GET", "/services");
  }
  search(req: SearchRequest) {
    return this.request<SearchResponse>("POST", "/search", req);
  }
  /** Stream mode's lines, matched by the daemon in one request. */
  matchFiles(lines: string[]) {
    return this.request<MatchResponse>("POST", "/files/match", { lines });
  }
  setNotes(id: number, notes: NoteInfo[]) {
    return this.request<FileDetail>("PUT", `/files/${id}/notes`, { notes });
  }
  editUrls(id: number, add: string[], remove: string[]) {
    return this.request<FileDetail>("POST", `/files/${id}/urls`, { add, remove });
  }
  setRating(id: number, service: string, value: RatingValue | null) {
    return this.request<FileDetail>("PUT", `/files/${id}/rating`, { service, value });
  }
  detail(id: number) {
    return this.request<FileDetail>("GET", `/files/${id}`);
  }
  /** Summaries for ids in the given order; unknown ids are dropped. */
  summaries(ids: number[]) {
    const body: SummariesBody = { ids };
    return this.request<FileSummary[]>("POST", "/files/summaries", body);
  }
  status() {
    return this.request<DaemonStatus>("GET", "/status");
  }
  qualityStats() {
    return this.request<QualityStats>("GET", "/quality");
  }
  qualityScan(again: boolean) {
    return this.request<QualityStats>("POST", "/quality/scan", { again });
  }
  qualityStop() {
    return this.request<QualityStats>("DELETE", "/quality/scan");
  }
  duplicateStats() {
    return this.request<DuplicateStats>("GET", "/duplicates/stats");
  }
  duplicatePairs(offset = 0, limit = 20) {
    return this.request<DuplicatePairsResponse>("GET", "/duplicates/pairs", undefined, { offset, limit });
  }
  searchDuplicates(distance: number) {
    return this.request<DuplicateSearchResponse>("POST", "/duplicates/search", { distance });
  }
  decideDuplicate(body: DuplicateDecisionBody) {
    return this.request<DuplicateStats>("POST", "/duplicates/decide", body);
  }
  batchDuplicates(policy: BatchPolicy) {
    return this.request<BatchResult>("POST", "/duplicates/batch", policy);
  }
  relationships(id: number) {
    return this.request<FileRelationships>("GET", `/files/${id}/relationships`);
  }
  similar(id: number, distance = 4, limit = 50) {
    return this.request<SimilarHit[]>("GET", `/files/${id}/similar`, undefined, { distance, limit });
  }
  editTags(body: TagsBatchBody) {
    return this.request<TagEditResponse>("POST", "/files/tags", body);
  }
  tagsSummary(ids: number[], service: string | null = null, limit = 500, display = false) {
    return this.request<TagCount[]>("POST", "/files/tags-summary", { ids, service, limit, display });
  }
  tagRules(service: string | null = null) {
    return this.request<TagRules>("GET", "/tags/rules", undefined, { service: service ?? undefined });
  }
  setTagRules(service: string | null, body: TagRulesBody) {
    return this.request<TagRules>("PUT", "/tags/rules", body, { service: service ?? undefined });
  }
  archive(ids: number[]) {
    return this.request<AffectedResponse>("POST", "/files/archive", { ids });
  }
  inbox(ids: number[]) {
    return this.request<AffectedResponse>("POST", "/files/inbox", { ids });
  }
  trash(ids: number[], reason?: string) {
    return this.request<AffectedResponse>("POST", "/files/trash", { ids, reason });
  }
  restore(ids: number[]) {
    return this.request<AffectedResponse>("POST", "/files/restore", { ids });
  }
  purge(ids: number[]) {
    return this.request<PurgeReport>("POST", "/files/purge", { ids, confirm: true });
  }
  /// Remove files as if never imported: any domain, bytes deleted, no
  /// deletion record, so the same files import again later as new.
  discard(ids: number[]) {
    return this.request<PurgeReport>("POST", "/files/discard", { ids, confirm: true });
  }
  autocomplete(prefix: string, service: string | null = null, limit = 15, display = false) {
    return this.request<AutocompleteHit[]>("GET", "/tags/autocomplete", undefined, {
      prefix,
      service: service ?? undefined,
      limit,
      display: display || undefined,
    });
  }
  upload(file: File, tags: string[] = [], archived = false) {
    return this.request<UploadResponse>("POST", "/import/upload", file, { tags, archived });
  }
  jobs() {
    return this.request<JobInfo[]>("GET", "/jobs");
  }
  createJob(body: CreateJobBody) {
    return this.request<JobInfo>("POST", "/jobs", body);
  }
  job(id: number) {
    return this.request<JobInfo>("GET", `/jobs/${id}`);
  }
  jobItems(id: number, offset = 0, limit = 200, status: JobItemStatus | null = null) {
    return this.request<JobItemsResponse>("GET", `/jobs/${id}/items`, undefined, { offset, limit, status: status ?? undefined });
  }
  jobLog(id: number, after = 0, limit = 500) {
    return this.request<JobLogLineInfo[]>("GET", `/jobs/${id}/log`, undefined, { after, limit });
  }
  jobAction(id: number, action: "pause" | "resume" | "cancel") {
    return this.request<JobInfo>("POST", `/jobs/${id}/${action}`);
  }
  deleteJob(id: number) {
    return this.request<DeletedResponse>("DELETE", `/jobs/${id}`);
  }
  downloaders() {
    return this.request<DownloadersInfo>("GET", "/downloaders");
  }
  importDownloaders(json: string) {
    return this.request<ImportDownloadersResponse>("POST", "/downloaders/import", { json });
  }
  subscriptions() {
    return this.request<SubscriptionInfo[]>("GET", "/subscriptions");
  }
  createSubscription(body: SubscriptionBody) {
    return this.request<SubscriptionInfo>("POST", "/subscriptions", body);
  }
  updateSubscription(id: number, body: SubscriptionBody) {
    return this.request<SubscriptionInfo>("PUT", `/subscriptions/${id}`, body);
  }
  deleteSubscription(id: number) {
    return this.request<DeletedResponse>("DELETE", `/subscriptions/${id}`);
  }
  /// Clear failed checks from "needs attention": one (by when it started) or all of a subscription's.
  clearSubscriptionFailures(id: number, startedMs?: number) {
    return this.request<SubscriptionInfo>("POST", `/subscriptions/${id}/clear-failures`, undefined, startedMs !== undefined ? { started_ms: startedMs } : undefined);
  }
  /// The subscriptions "pause all" paused that are still paused.
  subscriptionsPausedTogether() {
    return this.request<{ ids: number[] }>("GET", "/subscriptions/paused-together");
  }
  pauseAllSubscriptions() {
    return this.request<{ ids: number[] }>("POST", "/subscriptions/pause-all");
  }
  /// Resumes those "pause all" paused; any changed by hand since are left.
  resumeAllSubscriptions() {
    return this.request<{ resumed: number }>("POST", "/subscriptions/resume-all");
  }
  subscriptionAction(id: number, action: "run" | "pause" | "resume", query?: number) {
    return this.request<SubscriptionInfo>("POST", `/subscriptions/${id}/${action}`, undefined, action === "run" && query !== undefined ? { query } : undefined);
  }
  // Network: routes, cookies, headers, FlareSolverr.
  network() {
    return this.request<NetworkInfo>("GET", "/network");
  }
  setNetwork(settings: NetworkSettings) {
    return this.request<NetworkSettings>("PUT", "/network", settings);
  }
  putCookies(body: CookiesBody) {
    return this.request<DomainCookie[]>("POST", "/network/cookies", body);
  }
  deleteCookies(domain: string, name?: string) {
    return this.request<AffectedResponse>("DELETE", `/network/cookies/${encodeURIComponent(domain)}`, undefined, { name });
  }
  testRoute(name: string) {
    return this.request<RouteTest>("POST", `/network/routes/${encodeURIComponent(name)}/test`, {});
  }
  testSolver() {
    return this.request<SolverTest>("POST", "/network/solver/test", {});
  }
  accessKeys() {
    return this.request<AccessKeyInfo[]>("GET", "/access-keys");
  }
  // Accounts
  authConfig() {
    return this.request<AuthConfig>("GET", "/auth/config");
  }
  login(name: string, password: string) {
    return this.request<{ token: string; user: UserInfo }>("POST", "/auth/login", { name, password });
  }
  logout() {
    return this.request<void>("POST", "/auth/logout");
  }
  me() {
    return this.request<Me>("GET", "/auth/me");
  }
  changePassword(old: string, next: string) {
    return this.request<void>("POST", "/auth/password", { old, new: next });
  }
  claimOwner(body: { name: string; password: string }) {
    return this.request<UserInfo>("POST", "/auth/claim-owner", body);
  }
  signup(body: { name: string; password: string; invite?: string }) {
    return this.request<SignupOutcome>("POST", "/auth/signup", body);
  }
  accountSettings() {
    return this.request<AccountSettings>("GET", "/accounts/settings");
  }
  setAccountSettings(body: AccountSettings) {
    return this.request<AccountSettings>("PUT", "/accounts/settings", body);
  }
  users() {
    return this.request<UserInfo[]>("GET", "/users");
  }
  /// Requests for a subscription made on the booru: everyone's (for those
  /// who may decide them) or the caller's own.
  subRequests(all: boolean) {
    return this.request<SubRequestInfo[]>("GET", "/hybooru/api/requests", undefined, all ? { all: "true" } : undefined);
  }
  decideRequest(id: number, body: SubRequestDecision) {
    return this.request<SubRequestInfo>("POST", `/hybooru/api/requests/${id}/decide`, body);
  }
  /// Accounts with reported posts waiting, for those who may review them.
  reportUsers() {
    return this.request<ReportUser[]>("GET", "/hybooru/api/reports");
  }
  reportedPosts(user: number, q: string) {
    return this.request<ReportedPost[]>("GET", `/hybooru/api/reports/${user}`, undefined, q ? { q } : undefined);
  }
  resolveReports(user: number, body: ResolveReportsBody) {
    return this.request<{ files: number }>("POST", `/hybooru/api/reports/${user}/resolve`, body);
  }
  audit() {
    return this.request<AuditEntry[]>("GET", "/hybooru/api/audit");
  }
  undoAudit(id: number) {
    return this.request<void>("POST", `/hybooru/api/audit/${id}/undo`);
  }
  deleteRequest(id: number) {
    return this.request<void>("DELETE", `/hybooru/api/requests/${id}`);
  }
  createUser(body: { name: string; password: string; role: Role }) {
    return this.request<UserInfo>("POST", "/users", body);
  }
  updateUser(id: number, body: { role?: Role; disabled?: boolean; password?: string }) {
    return this.request<UserInfo>("PATCH", `/users/${id}`, body);
  }
  deleteUser(id: number) {
    return this.request<void>("DELETE", `/users/${id}`);
  }
  approveUser(id: number) {
    return this.request<UserInfo>("POST", `/users/${id}/approve`);
  }
  rejectUser(id: number) {
    return this.request<void>("POST", `/users/${id}/reject`);
  }
  /// The roles of the library's own making, highest first, and whether
  /// the caller may change them.
  roles() {
    return this.request<RolesInfo>("GET", "/roles");
  }
  /// Make a role (id 0) or change one.
  saveRole(role: CustomRole) {
    return this.request<CustomRole>("POST", "/roles", role);
  }
  deleteRole(id: number) {
    return this.request<void>("DELETE", `/roles/${id}`);
  }
  /// Every role, in its new order, highest first. A role never goes above
  /// one of a higher rank; the server refuses that.
  orderRoles(order: number[]) {
    return this.request<CustomRole[]>("PUT", "/roles/order", { order });
  }
  /// The roles an account holds, set anew (the highest decides).
  setRoles(id: number, roles: number[]) {
    return this.request<UserInfo>("PUT", `/users/${id}/roles`, { roles });
  }
  /// The server's recent log (newest last) and the level it writes at.
  serverLog(limit = 1000) {
    return this.request<ServerLog>("GET", "/server/log", undefined, { limit: String(limit) });
  }
  setLogLevel(level: string) {
    return this.request<ServerLog>("PUT", "/server/log/level", { level });
  }
  invites() {
    return this.request<InviteInfo[]>("GET", "/invites");
  }
  createInvite(body: NewInvite) {
    return this.request<InviteInfo>("POST", "/invites", body);
  }
  blocks() {
    return this.request<BlockInfo[]>("GET", "/blocks");
  }
  createBlock(body: NewBlock) {
    return this.request<BlockInfo>("POST", "/blocks", body);
  }
  liftBlock(id: number) {
    return this.request<BlockInfo>("DELETE", `/blocks/${id}`);
  }
  userAddresses(id: number) {
    return this.request<string[]>("GET", `/users/${id}/addresses`);
  }
  identitySettings() {
    return this.request<IdentitySettings>("GET", "/accounts/identity");
  }
  setIdentitySettings(body: IdentitySettings) {
    return this.request<IdentitySettings>("PUT", "/accounts/identity", body);
  }
  revokeInvite(code: string) {
    return this.request<void>("DELETE", `/invites/${encodeURIComponent(code)}`);
  }
  setKeyRole(prefix: string, role: Role) {
    return this.request<AccessKeyInfo[]>("PUT", `/access-keys/${encodeURIComponent(prefix)}/role`, { role });
  }
  contentRules() {
    return this.request<ContentRules>("GET", "/content-rules");
  }
  setContentRules(body: ContentRules) {
    return this.request<ContentRules>("PUT", "/content-rules", body);
  }
  sourceTags() {
    return this.request<SourceTags>("GET", "/source-tags");
  }
  setSourceTags(enabled: boolean) {
    return this.request<SourceTags>("PUT", "/source-tags", { enabled });
  }
  /// Sites whose files already in the library lack their source tag.
  sourceTagsMissing() {
    return this.request<SourceTagsMissing>("GET", "/source-tags/missing");
  }
  applySourceTags(sites: string[]) {
    return this.request<SourceTagsApplied>("POST", "/source-tags/apply", { sites });
  }
  taggingRules() {
    return this.request<TaggingRules>("GET", "/tagging-rules");
  }
  setTaggingRules(body: TaggingRules) {
    return this.request<TaggingRules>("PUT", "/tagging-rules", body);
  }
  clearAiTags(body: ClearAiTagsBody) {
    return this.request<ClearAiTagsResponse>("POST", "/tagging-rules/clear-ai-tags", body);
  }
  createKey(body: CreateKeyBody) {
    return this.request<CreateKeyResponse>("POST", "/access-keys", body);
  }
  revokeKey(keyOrPrefix: string) {
    return this.request<RevokeResponse>("DELETE", `/access-keys/${encodeURIComponent(keyOrPrefix)}`);
  }
  /**
   * Many thumbnails in one round trip. The body is a sequence of
   * `u32 id, u16 mime length, mime, u32 data length, data` entries, little
   * endian; files without a thumbnail are missing from the result.
   */
  async thumbnailPack(ids: number[]): Promise<Map<number, Blob>> {
    const url = new URL(this.base() + "/files/thumbnails", window.location.origin);
    url.searchParams.set("ids", ids.join(","));
    const res = await fetch(url.toString(), { headers: this.headers() });
    if (!res.ok) throw new ApiError(res.status, res.statusText);
    const buf = new Uint8Array(await res.arrayBuffer());
    const view = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
    const out = new Map<number, Blob>();
    let pos = 0;
    const dec = new TextDecoder();
    while (pos + 10 <= buf.length) {
      const id = view.getUint32(pos, true);
      const mimeLen = view.getUint16(pos + 4, true);
      const mime = dec.decode(buf.subarray(pos + 6, pos + 6 + mimeLen));
      const dataLen = view.getUint32(pos + 6 + mimeLen, true);
      const start = pos + 10 + mimeLen;
      if (start + dataLen > buf.length) break;
      out.set(id, new Blob([buf.subarray(start, start + dataLen)], { type: mime }));
      pos = start + dataLen;
    }
    return out;
  }
  /** A smaller copy of a picture, to show while the picture itself loads. */
  previewUrl(id: number) {
    return this.mediaUrl(`/files/${id}/preview`);
  }
  // Nexus, the game library
  games(search: Partial<GameSearch>) {
    return this.request<GameList>("POST", "/nexus/search", search);
  }
  game(id: number) {
    return this.request<Game>("GET", `/nexus/games/${id}`);
  }
  addGame(body: GameBody) {
    return this.request<Game>("POST", "/nexus/games", body);
  }
  editGame(id: number, body: GameBody) {
    return this.request<Game>("PATCH", `/nexus/games/${id}`, body);
  }
  /// `bad`: marked as a bad game, which Nexus then refuses to add again.
  deleteGame(id: number, bad = false) {
    return this.request<DeletedResponse>("DELETE", `/nexus/games/${id}${bad ? "?bad=true" : ""}`);
  }
  setGameCover(id: number, picture: Blob) {
    return this.request<Game>("PUT", `/nexus/games/${id}/cover`, picture);
  }
  setGameBanner(id: number, picture: Blob) {
    return this.request<Game>("PUT", `/nexus/games/${id}/banner`, picture);
  }
  /** A game added from its page's address, which the server then reads (or the game that already has it). */
  addGameFromUrl(url: string) {
    return this.request<GameFromUrl>("POST", "/nexus/games/from-url", { url } as GameFromUrlBody);
  }
  /** A picture added to a game's gallery. */
  addGameScreenshot(id: number, picture: Blob) {
    return this.request<Game>("PUT", `/nexus/games/${id}/screenshots`, picture);
  }
  /** Every picture kept for a game, newest first, by name. */
  gamePictures(id: number) {
    return this.request<string[]>("GET", `/nexus/games/${id}/pictures`);
  }
  /** The cover or banner set from a kept picture (`image`) or a web address the server fetches (`url`). */
  setGamePictureFrom(id: number, body: GamePictureBody) {
    return this.request<Game>("POST", `/nexus/games/${id}/picture`, body);
  }
  gameTags(like: string, limit = 20) {
    return this.request<GameTag[]>("GET", "/nexus/tags", undefined, { like, limit });
  }
  importGameVault(body: GameVaultImportBody) {
    return this.request<GameVaultImport>("POST", "/nexus/import/gamevault", body);
  }
  nexusSettings() {
    return this.request<NexusSettings>("GET", "/nexus/settings");
  }
  setNexusSettings(body: NexusSettings) {
    return this.request<NexusSettings>("PUT", "/nexus/settings", body);
  }
  /** Read these games' sites for new releases (or refetch metadata & images when refetch=true). */
  nexusCheck(games: number[], refetch = false) {
    return this.request<NexusTask>("POST", "/nexus/check", { games, refetch });
  }
  /** Where a game's files are in the game library, and whether they are there. */
  gamePlace(game: number) {
    return this.request<GameFolder>("GET", `/nexus/games/${game}/place`);
  }
  /** Upload one file into the game's folder in the game library. */
  putGameFolderFile(game: number, relPath: string, file: Blob) {
    const encoded = relPath.split("/").map(encodeURIComponent).join("/");
    return this.request<void>("PUT", `/nexus/games/${game}/folder/${encoded}`, file);
  }
  /** Measure the game's folder and record its size on the game. */
  finishGameFolder(game: number, version: string) {
    return this.request<Game>("POST", `/nexus/games/${game}/folder-finish`, { version });
  }
  nexusTasks() {
    return this.request<NexusTasks>("GET", "/nexus/tasks");
  }
  nexusTask(id: number, what: "pause" | "resume" | "cancel" | "first") {
    return this.request<NexusTask | null>("POST", `/nexus/tasks/${id}/${what}`);
  }
  removeNexusTask(id: number) {
    return this.request<DeletedResponse>("DELETE", `/nexus/tasks/${id}`);
  }
  /** Fetch one of a release's links to the NAS. */
  nexusDownload(game: number, version: string, url: string) {
    return this.request<NexusTask>("POST", `/nexus/games/${game}/download`, { version, url });
  }
  /** Send a file to the NAS as one of the game's archives. */
  putGameArchive(game: number, file: File, version: string) {
    return this.request<Game>("PUT", `/nexus/games/${game}/archives`, file, { name: file.name, version, kind: "release" });
  }
  deleteGameArchive(game: number, name: string) {
    return this.request<Game>("DELETE", `/nexus/games/${game}/archives/${encodeURIComponent(name)}`);
  }
  /** An archive's address, for a plain download link. */
  gameArchiveUrl(game: number, name: string) {
    return this.mediaUrl(`/nexus/games/${game}/archives/${encodeURIComponent(name)}`);
  }
  /** A cover or screenshot Nexus keeps, by its name. */
  gameImageUrl(name: string) {
    return this.mediaUrl(`/nexus/images/${encodeURIComponent(name)}`);
  }
  thumbnailUrl(id: number) {
    return this.mediaUrl(`/files/${id}/thumbnail`);
  }
  /** Server-sent events of every library change; the key rides in the query. */
  eventsUrl() {
    return this.mediaUrl("/events");
  }

  // Pages: stored in the library so every client sees the same tabs and
  // arrangements. `client` is this tab's id, echoed in change events.
  pages() {
    return this.request<PageInfo[]>("GET", "/pages");
  }
  page(id: string) {
    return this.request<PageInfo>("GET", `/pages/${encodeURIComponent(id)}`);
  }
  putPage(id: string, body: PageBody, client: string) {
    return this.request<PageInfo>("PUT", `/pages/${encodeURIComponent(id)}`, body, { client });
  }
  deletePage(id: string, client: string) {
    return this.request<DeletedResponse>("DELETE", `/pages/${encodeURIComponent(id)}`, undefined, { client });
  }
  pageFiles(id: string, offset = 0, limit = 256) {
    return this.request<PageFilesResponse>("GET", `/pages/${encodeURIComponent(id)}/files`, undefined, { offset, limit });
  }
  /**
   * Move files (newest first) next to `anchor` in the import-time order.
   * The daemon edits their import times, so every view and viewer agrees.
   */
  arrange(ids: number[], anchor: number, place: Place) {
    return this.request<ArrangeResponse>("POST", "/files/arrange", { ids, anchor, place });
  }
  activity(days = 365) {
    return this.request<LibraryActivity>("GET", "/stats/activity", undefined, { days });
  }
  contentUrl(id: number) {
    return this.mediaUrl(`/files/${id}/content`);
  }
  // Notices the daemon keeps: every app shows the same panel.
  notices() {
    return this.request<NoticeInfo[]>("GET", "/notices");
  }
  notify(body: NoticeBody) {
    return this.request<NoticeInfo>("POST", "/notices", body);
  }
  markNoticesRead(ids: number[], all = false) {
    return this.request<AffectedResponse>("POST", "/notices/read", { ids, all });
  }
  deleteNotice(id: number) {
    return this.request<DeletedResponse>("DELETE", `/notices/${id}`);
  }
  clearNotices() {
    return this.request<AffectedResponse>("DELETE", "/notices");
  }
  // Where the library lives: the welcome screen and Settings > Library.
  setup() {
    return this.request<SetupStatus>("GET", "/setup");
  }
  /** Start with the empty library: no welcome screen again. */
  setupWelcomed() {
    return this.request<void>("POST", "/setup/welcomed");
  }
  /** Folders on the daemon's machine; no path lists the drives. */
  folders(path: string) {
    return this.request<FolderListing>("GET", "/setup/folders", undefined, { path });
  }
  checkHydrus(path: string) {
    return this.request<HydrusCheck>("GET", "/setup/hydrus", undefined, { path });
  }
  importHydrus(dbDir: string, root: string) {
    return this.request<SetupTask>("POST", "/setup/import-hydrus", { db_dir: dbDir, root });
  }
  /** Switch to the library in a folder, making an empty one if it has none. */
  openLibrary(root: string) {
    return this.request<SetupTask>("POST", "/setup/open", { root });
  }
  /** The database backups in a folder, newest first. */
  backupsIn(path: string) {
    return this.request<BackupEntry[]>("GET", "/setup/backups", undefined, { path });
  }
  /** Make a library in `root` from a backup file, and switch to it. */
  restoreBackup(backup: string, root: string) {
    return this.request<SetupTask>("POST", "/setup/restore", { backup, root });
  }
  /** The library's files are in this folder now. */
  setFilesLocation(filesRoot: string) {
    return this.request<SetupTask>("POST", "/setup/files", { files_root: filesRoot });
  }
  backupStatus() {
    return this.request<BackupStatus>("GET", "/backup");
  }
  saveBackupSettings(body: BackupSettingsBody) {
    return this.request<BackupStatus>("PUT", "/backup", body);
  }
  runBackup() {
    return this.request<BackupStatus>("POST", "/backup/run");
  }
  /** Compare the database with the files folder. */
  recoverScan() {
    return this.request<RecoverScan>("POST", "/recover/scan");
  }
  /** Queue a job that downloads lost files again from their urls. */
  recoverMissing() {
    return this.request<JobInfo>("POST", "/recover/missing");
  }
  /** Queue an import of files on disk the database does not know. */
  recoverUnknown() {
    return this.request<JobInfo>("POST", "/recover/unknown");
  }
}
