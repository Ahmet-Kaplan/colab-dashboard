import type { BootStage, DriveStatus, TourSectionId } from '../types/api';

export type Language = 'tr' | 'en';

export interface Translations {
  /** BCP 47 locale used for date/time formatting in this language. */
  locale: string;
  appName: string;
  common: {
    loading: string;
    /** Lazy page fallback; `{page}` is the page name from `nav`. */
    loadingView: string;
    copied: string;
    copyFailed: string;
    /** CU burn-rate unit, shown after a number everywhere a rate appears. */
    cuPerHour: string;
  };
  /** Startup screen and page-level load failures. */
  boot: {
    hint: string;
    slow: string;
    failedTitle: string;
    failedHint: string;
    retry: string;
    viewFailedTitle: string;
    viewFailedBody: string;
    reload: string;
    backToDashboard: string;
  };
  nav: {
    dashboard: string;
    chat: string;
    flux: string;
    tts: string;
    router: string;
    mcp: string;
    logs: string;
    settings: string;
    machines: string;
    models: string;
    driveCache: string;
    jobs: string;
    files: string;
    video: string;
    groupStudios: string;
    groupSystem: string;
  };
  files: {
    title: string;
    hint: string;
    source: { local: string; drive: string; vm: string };
    target: { vm: string; local: string; drive: string };
    localPath: string;
    drivePath: string;
    vmPath: string;
    serviceLabel: string;
    rootLabel: string;
    rootWorkspace: string;
    rootOutputs: string;
    load: string;
    refresh: string;
    empty: string;
    searchPlaceholder: string;
    selectedCount: string;
    transferSelected: string;
    dropHint: string;
    transferQueue: string;
    queueEmpty: string;
    cancel: string;
    destination: string;
    presetInputs: string;
    presetModels: string;
    presetOutputs: string;
    presetCustom: string;
    driveFolderLabel: string;
    serviceNotRunning: string;
    errorSelectTarget: string;
    localTargetHint: string;
    driveTargetHint: string;
    transfer: string;
    up: string;
    openFolder: string;
    saveToDrive: string;
    };
  connector: {
    title: string;
    hint: string;
    backend: string;
    backendCli: string;
    backendConnector: string;
    runtimeUrl: string;
    notebookUrl: string;
    clientId: string;
    accountSub: string;
    jwksUrl: string;
    saveHint: string;
    tokenLabel: string;
    tokenPlaceholder: string;
    tokenSave: string;
    tokenClear: string;
    tokenSet: string;
    tokenMissing: string;
    exportNotebook: string;
    exported: string;
    verify: string;
    verifying: string;
    verified: string;
    sessions: string;
    loading: string;
  };
  video: {
    title: string;
    hint: string;
    prompt: string;
    model: string;
    duration: string;
    fps: string;
    width: string;
    height: string;
    steps: string;
    seed: string;
    generate: string;
    generating: string;
    cancel: string;
    result: string;
    frames: string;
    actualDuration: string;
    download: string;
    empty: string;
  };
  driveCache: {
    title: string;
    refresh: string;
    refreshing: string;
    loading: string;
    openDriveSettings: string;
    retry: string;
    disabledTitle: string;
    disabledBody: string;
    setupRequiredTitle: string;
    setupRequiredBody: string;
    emptyTitle: string;
    emptyPath: string;
    noMatchesTitle: string;
    clearFilters: string;
    cacheUsageLabel: string;
    driveQuotaLabel: string;
    quotaUnavailable: string;
    quotaFree: string;
    repoCount: string;
    fileCount: string;
    searchPlaceholder: string;
    clearSearch: string;
    filterAll: string;
    sortLabel: string;
    sortOptions: {
      size_desc: string;
      size_asc: string;
      name_asc: string;
      name_desc: string;
      status: string;
      modified_desc: string;
    };
    status: {
      verified: string;
      partial: string;
      unverified: string;
      mismatch: string;
    };
    statusNotes: {
      verified: string;
      partial: string;
      unverified: string;
      mismatch: string;
    };
    expandFiles: string;
    collapseFiles: string;
    colPath: string;
    colSize: string;
    colModified: string;
    noFiles: string;
    trashAction: string;
    inUse: string;
    notRemovable: string;
    trashModalTitle: string;
    trashModalBody: string;
    trashRedownloadWarning: string;
    trashCancel: string;
    trashConfirm: string;
    trashing: string;
    trashedToast: string;
  };
  models: {
    title: string;
    addModel: string;
    editModel: string;
    closeWizard: string;
    search: string;
    emptyTitle: string;
    emptyDrive: string;
    clear: string;
    locked: string;
    allLanguages: string;
    unknownLanguage: string;
    languageSpecific: string;
    multilingual: string;
    pickModel: string;
    modelLanguage: string;
    variant: string;
    filterAll: string;
    useModel: string;
    activeBadge: string;
    editAction: string;
    removeAction: string;
    bilgeWarning: string;
    bilgeTerms: string;
    bilgeGemma: string;
    sourceHf: string;
    sourceDrive: string;
    formats: {
      transformers_safetensors: string;
      diffusers_safetensors: string;
      vits_safetensors: string;
      piper_onnx: string;
      unknown: string;
    };
    formatHints: {
      qwen_vl: string;
      flux: string;
      tts_tr: string;
    };
    wizard: {
      stepsLabel: string;
      stepService: string;
      stepSource: string;
      stepDetails: string;
      stepReview: string;
      chooseService: string;
      chooseSource: string;
      hfRepoLabel: string;
      hfRepoPlaceholder: string;
      drivePathLabel: string;
      drivePathPlaceholder: string;
      validate: string;
      validating: string;
      validatedOk: string;
      safetyBadge: string;
      filesMatched: string;
      gatedNotice: string;
      openHfSettings: string;
      openDriveSettings: string;
      driveNotConnected: string;
      driveBrowseLabel: string;
      driveRoot: string;
      driveUp: string;
      driveRefresh: string;
      driveEmptyFolder: string;
      driveSelectFolder: string;
      driveSelectCurrent: string;
      driveSelectFile: string;
      driveLoading: string;
      displayName: string;
      displayNamePlaceholder: string;
      recommendedGpu: string;
      estimatedVram: string;
      noSuitableSingleGpu: string;
      supportsVision: string;
      supportsImageReference: string;
      defaultVoice: string;
      defaultVoicePlaceholder: string;
      requiresHfToken: string;
      reviewService: string;
      reviewSource: string;
      reviewLocation: string;
      reviewFormat: string;
      reviewHardware: string;
      selectOnSave: string;
      back: string;
      next: string;
      save: string;
      saving: string;
      editStep: string;
      rejections: {
        unsupported_service: string;
        invalid_hf_repo: string;
        invalid_drive_path: string;
        drive_not_connected: string;
        not_found: string;
        hf_auth_required: string;
        arbitrary_code_blocked: string;
        unsafe_weights_blocked: string;
        unsupported_format: string;
        network_error: string;
      };
    };
  };
  machines: {
    title: string;
    subtitle: string;
    /** Machine count heading; `{count}` is replaced. */
    countOne: string;
    countMany: string;
    accountFilter: string;
    allAccounts: string;
    activeAccountTag: string;
    readOnly: string;
    readOnlyHint: string;
    noMachinesInAccount: string;
    refresh: string;
    lastUpdated: string;
    empty: string;
    listError: string;
    listErrorHint: string;
    loadingHint: string;
    request: {
      title: string;
      hint: string;
      gpu: string;
      fallbacks: string;
      start: string;
      cancel: string;
      dismiss: string;
      /** `{gpu}` is replaced. */
      searching: string;
      /** `{gpu}` and `{name}` are replaced. */
      ready: string;
      /** `{time}` is replaced. */
      readyHint: string;
      failed: string;
      cancelled: string;
    };
    origin: { dashboard: string; cli: string; external: string };
    originHint: { dashboard: string; cli: string; external: string };
    unnamed: string;
    uptime: string;
    uptimeSeen: string;
    stop: string;
    stopping: string;
    confirmTitle: string;
    confirmBody: string;
    confirmExternal: string;
    confirmYes: string;
    cancel: string;
    liveLoad: string;
    liveLoadHint: string;
    estimatedRate: string;
    idleCost: string;
    loadPending: string;
    loadError: string;
    loadFirstHint: string;
    loadUpdating: string;
    loadOff: string;
    loadStale: string;
    retry: string;
    updating: string;
    secondsShort: string;
    gpuUtil: string;
    vram: string;
    cpu: string;
    ram: string;
    disk: string;
    temp: string;
    power: string;
    loadAvg: string;
    sampled: string;
    creditTitle: string;
    balance: string;
    rateNow: string;
    spentInRange: string;
    timeLeft: string;
    peakRate: string;
    avgRate: string;
    topups: string;
    range: { '24h': string; '7d': string; '30d': string };
    balanceChart: string;
    spendChart: string;
    noHistory: string;
    trackingSince: string;
    showTable: string;
    hideTable: string;
    colTime: string;
    colSpent: string;
    colTopup: string;
    colPeak: string;
    colMachines: string;
    perHour: string;
    /** Active-VM count; `{count}` is replaced. */
    vmCountOne: string;
    vmCountMany: string;
    /** Duration unit suffixes: days / hours / minutes. */
    unitDay: string;
    unitHour: string;
    unitMinute: string;
    notSampled: string;
    externalNotebook: string;
  };
  tray: {
    title: string;
    refresh: string;
    openApp: string;
    balance: string;
    burnRate: string;
    idle: string;
    loading: string;
    emptyTitle: string;
    emptyBody: string;
  };
  topbar: {
    cuBalance: string;
    burnRate: string;
    activeVms: string;
    /** Tooltip for the account-wide VM count; `{total}`, `{own}`, `{other}` are replaced. */
    activeVmsBreakdown: string;
    apiUrl: string;
    routerEndpoints: string;
    openaiRouter: string;
    anthropicRouter: string;
    compatRouter: string;
    snippetsBtn: string;
    copied: string;
    shutdownTrigger: string;
    shutdownMenuTitle: string;
    shutdownAllOption: string;
    shutdownSelectedBtn: string;
    shutdownConfirmTitle: string;
    shutdownConfirmBody: string;
    shutdownConfirmBtn: string;
    trayKillAllWarning: string;
    trayKillAllBody: string;
    trayQuitConfirmTitle: string;
    trayQuitConfirmBody: string;
    trayQuitConfirmWarning: string;
    trayQuitConfirmBtn: string;
    cancel: string;
    tutorialTooltip: string;
    refreshUsage: string;
    mockMode: string;
    tourMenuTitle: string;
    tourResetAll: string;
    setupChecklist: string;
    tipsOff: string;
    dailyShort: string;
    sessionShort: string;
    lastRefreshed: string;
    guardrailTriggered: string;
    guardrailDaily: string;
    guardrailSession: string;
    noAccount: string;
    switchAccount: string;
    switchVmWarning: string;
    manageAccounts: string;
    addAccount: string;
    refreshAccountsUsage: string;
    stopAndSwitch: string;
    reauthNeeded: string;
  };
  status: {
    sleeping: string;
    starting: string;
    running: string;
    stopping: string;
    error: string;
  };
  bootStages: Record<BootStage, string>;
  wake: {
    sleepingAuto: string;
    sleepingManual: string;
  };
  services: {
    /** Next step under a service's runtime error. */
    errorHint: string;
    /** Next step when the error says a VM may still be running (Start is not the fix). */
    errorHintRunning: string;
    /** Action button that opens Settings directly on the Hugging Face step. */
    openHfSettings: string;
    /** Action link that opens the model's Hugging Face page to accept gated terms. */
    openHfModelPage: string;
    /** Action button that opens Settings for Google account reconnection. */
    openAccountSettings: string;
    qwen_vl: { title: string };
    flux: { title: string };
    tts_tr: { title: string };
    blender: { title: string };
    model: string;
    gpu: string;
    highRam: string;
    /** Suffix on a GPU another service is already using. */
    gpuBusy: string;
    retryGpus: string;
    /** Tag shown when no fallback GPU is selected: the start waits for the chosen GPU only. */
    retryNone: string;
    retryGpusHint: string;
    retryAskRemember: string;
    retryOnceActive: string;
    where: string;
    whereMachines: string;
    whereNew: string;
    newMachineSettings: string;
    highRamUnsupported: string;
    /** Shown while the chosen GPU has no capacity; `{gpu}` is replaced. */
    retryAskTitle: string;
    retryAskHint: string;
    /** Button that allows one more GPU; `{gpu}` and `{vram}` are replaced. */
    retryAskAdd: string;
    /** `{free}` is replaced with the free VRAM in GB. */
    machineFreeVram: string;
    machineHint: string;
    machineHintExternal: string;
    startOnMachine: string;
    idleRemaining: string;
    idleSleeping: string;
    start: string;
    stop: string;
    starting: string;
    stopping: string;
    openPlayground: string;
    hfTokenTag: string;
    driveSourceTag: string;
    uncensoredTag: string;
    standardTag: string;
    driveStatus: Record<DriveStatus | 'off', string>;
    resources: {
      panelTitle: string;
      collecting: string;
      gpu: string;
      vram: string;
      ram: string;
      disk: string;
      cpu: string;
      coresUnit: string;
    };
  };
  dashboard: {
    title: string;
    apiSnippets: string;
    logsTitle: string;
    logsAll: string;
    logsClear: string;
    logsEmpty: string;
    logsAutoScroll: string;
    logsExpand: string;
    logsCollapse: string;
  };
  snippets: {
    title: string;
    copy: string;
    copied: string;
    chatTab: string;
    fluxTab: string;
    ttsTab: string;
    codexTab: string;
    claudeTab: string;
    codexEnvLabel: string;
    codexConfigLabel: string;
    claudeCliLabel: string;
    claudeSdkLabel: string;
  };
  logsPage: {
    title: string;
    serviceFilter: string;
    levelFilter: string;
    searchPlaceholder: string;
    allServices: string;
    allLevels: string;
    systemService: string;
    pauseScroll: string;
    resumeScroll: string;
    clear: string;
    empty: string;
    emptyNoLogsTitle: string;
    emptyNoLogs: string;
    resetFilters: string;
    exportTitle: string;
    formatLabel: string;
    formatLog: string;
    formatJson: string;
    formatMarkdown: string;
    saveFile: string;
    copyClipboard: string;
    savedTo: string;
    copiedClipboard: string;
    redactedCount: string;
    loadOlder: string;
  };
  tour: {
    back: string;
    next: string;
    gotIt: string;
    skip: string;
    skipAll: string;
    close: string;
    skippedToast: string;
    skippedAllToast: string;
    progress: string;
    sections: Record<TourSectionId, string>;
  };
  chat: {
    title: string;
    /** Screen-reader name of the message box (its placeholder is a hint, not a name). */
    messageLabel: string;
    newChat: string;
    untitledChat: string;
    threadsToggle: string;
    rename: string;
    deleteChat: string;
    clear: string;
    stopStream: string;
    placeholder: string;
    send: string;
    attachImage: string;
    dropHint: string;
    emptyState: string;
    emptyTitle: string;
    emptyWakeHint: string;
    streaming: string;
    systemPrompt: string;
    systemPromptToggle: string;
    temperature: string;
    maxTokens: string;
    thinkingLabel: string;
    stopped: string;
    imageAttached: string;
    loadOlder: string;
  };
  router: {
    title: string;
    authSection: string;
  };
  mcp: {
    title: string;
    enabledLabel: string;
    portLabel: string;
    applyPort: string;
    approvalModeLabel: string;
    modeDirect: string;
    modeApproval: string;
    httpEndpoint: string;
    stdioCommand: string;
    copySnippet: string;
    snippetCopied: string;
    showSnippet: string;
    hideSnippet: string;
    pendingTitle: string;
    approve: string;
    reject: string;
    auditTitle: string;
    allTools: string;
    allStatuses: string;
    clearAudit: string;
    emptyAudit: string;
    emptyAuditTitle: string;
    emptyAuditHint: string;
    emptyAuditDisabled: string;
    emptyFiltered: string;
    resetFilters: string;
    argumentsLabel: string;
    resultLabel: string;
    replayLabel: string;
    rejectedByUser: string;
    approvalTimedOut: string;
    status: {
      pending_approval: string;
      running: string;
      completed: string;
      rejected: string;
      error: string;
    };
  };
  flux: {
    title: string;
    promptLabel: string;
    promptPlaceholder: string;
    negativeLabel: string;
    negativePlaceholder: string;
    sizeLabel: string;
    stepsLabel: string;
    seedLabel: string;
    seedPlaceholder: string;
    loraLabel: string;
    loraPlaceholder: string;
    generate: string;
    generating: string;
    downloadPng: string;
    emptyGallery: string;
    emptyGalleryTitle: string;
    emptyGalleryHint: string;
    modelLabel: string;
    historyTitle: string;
    clearHistory: string;
    reusePrompt: string;
    deleteImage: string;
    refImagesLabel: string;
    /** Screen-reader name of a reference thumbnail's remove button; `{name}` is the file name. */
    removeRef: string;
    refDropHint: string;
    refBrowse: string;
    refLimitError: string;
    refSizeError: string;
    refTypeError: string;
    invalidImageResponse: string;
    fileReadError: string;
  };
  tts: {
    title: string;
    modelLabel: string;
    languageLabel: string;
    voiceLabel: string;
    formatLabel: string;
    textLabel: string;
    textPlaceholder: string;
    presetsLabel: string;
    cloneLabel: string;
    cloneHint: string;
    cloneUploaded: string;
    cloneClear: string;
    cloneSupported: string;
    refTextLabel: string;
    refTextPlaceholder: string;
    refAudioRequired: string;
    unsupportedLanguage: string;
    synthesize: string;
    synthesizing: string;
    downloadAudio: string;
    playAudio: string;
    stopAudio: string;
    nativePlaybackNotice: string;
    noPlaybackNotice: string;
    historyTitle: string;
    emptyHistory: string;
    emptyHistoryTitle: string;
    emptyHistoryHint: string;
    presets: string[];
  };
  jobs: {
    title: string;
    tabs: { logs: string; sessions: string; history: string };
    refresh: string;
    emptyTitle: string;
    emptyBody: string;
    noSessions: string;
    state: { failed: string; stalled: string; running: string; finished: string; quiet: string };
    progress: string;
    eta: string;
    speed: string;
    silent: string;
    session: string;
    metrics: string;
    lastError: string;
    jumpToError: string;
    selectJob: string;
    noLogSelected: string;
    noMetrics: string;
    searchJobs: string;
    logTitle: string;
    runsSummary: string;
    machineHours: string;
    spendToday: string;
    spend30d: string;
    sessionsTitle: string;
    sessionsEmpty: string;
    eventsEmpty: string;
    eventCode: string;
    eventOutput: string;
    eventError: string;
    eventImages: string;
    ledgerEmpty: string;
    ledgerFilterAll: string;
    ledgerFilterFailed: string;
    ledgerRetry: string;
    ledgerRetrying: string;
    ledgerEvents: string;
    ledgerStatus: {
      queued: string;
      running: string;
      succeeded: string;
      failed: string;
      cancelled: string;
      interrupted: string;
      needs_attention: string;
    };
    ledgerKind: { service_start: string; service_stop: string; image: string };
  };
  attention: {
    title: string;
    allClear: string;
    critical: string;
    warning: string;
    copyCommand: string;
    kinds: { orphan: string; runway: string; idle: string; stalled: string; failed: string };
  };
  palette: {
    placeholder: string;
    pages: string;
    noResults: string;
    hint: string;
  };
  settings: {
    sections: { general: string; access: string; accounts: string; models: string; api: string; updates: string; alerts: string; };
    alerts: {
      title: string;
      idleLabel: string;
      stallLabel: string;
      runwayLabel: string;
      logDirsLabel: string;
      logDirsHint: string;
      addDir: string;
      removeDir: string;
      backupTitle: string;
      backupBody: string;
      exportBackup: string;
      importPathLabel: string;
      importPathHint: string;
      importBackup: string;
      exportDone: string;
      restoreDone: string;
      minutesUnit: string;
      hoursUnit: string;
    };
    appPreferences: string;
    wizard: {
      driveHelp: string;
      advanced: string;
      hfTitle: string;
      hfHelp: string;
      getToken: string;
      review: string;
      reviewTitle: string;
      reviewHelp: string;
      reviewAction: string;
      finish: string;
      tokenSet: string;
      noToken: string;
      edit: string;
      off: string;
      customClient: string;
    };
    title: string;
    save: string;
    saved: string;
    saveErrorHint: string;
    saving: string;
    idleSection: string;
    minutesUnit: string;
    autoWakeTitle: string;
    closeToTrayTitle: string;
    notificationsSectionTitle: string;
    notificationsTitle: string;
    notificationSoundTitle: string;
    testNotification: string;
    retryRoundsLabel: string;
    retryCooldownLabel: string;
    numberRange: string;
    numberClamped: string;
    numberReverted: string;
    secondsUnit: string;
    driveAccountLabel: string;
    driveStorageLabel: string;
    drivePersistentSetup: string;
    drivePersistentReady: string;
    drivePersistentClear: string;
    driveDesktopWaiting: string;
    driveDesktopCancel: string;
    driveDesktopFinishing: string;
    driveDesktopOffline: string;
    driveConsentDenied: string;
    driveOAuthClientError: string;
    driveApiDisabled: string;
    driveForbidden: string;
    driveWrongAccount: string;
    driveVerifyFailed: string;
    driveNoCallback: string;
    driveConsentPending: string;
    driveSessionExpired: string;
    driveCacheReadFailed: string;
    driveDesktopCacheTitle: string;
    driveDesktopCacheConnect: string;
    driveDesktopCacheReconnect: string;
    driveDesktopCacheInspect: string;
    driveDesktopCacheRefreshing: string;
    driveDesktopCacheEmpty: string;
    driveDesktopCacheFiles: string;
    driveDesktopCacheFolder: string;
    apiSection: string;
    routerEndpointsLabel: string;
    apiPort: string;
    mcpPort: string;
    apiKey: string;
    apiKeyPlaceholder: string;
    generateKey: string;
    copyKey: string;
    clearKey: string;
    showKey: string;
    hideKey: string;
    apiKeys: {
      title: string;
      backendKeychain: string;
      backendFile: string;
      enableLabel: string;
      enableHint: string;
      legacyLabel: string;
      rotate: string;
      revoke: string;
      noKey: string;
      created: string;
      lastUsed: string;
      never: string;
      newKeyWarning: string;
      fingerprint: string;
      serviceScoped: string;
    };
    externalEndpoints: {
      title: string;
      hint: string;
      add: string;
      edit: string;
      save: string;
      cancel: string;
      delete: string;
      check: string;
      open: string;
      enabled: string;
      disabled: string;
      name: string;
      kind: string;
      baseUrl: string;
      modelId: string;
      healthPath: string;
      apiKey: string;
      apiKeyHint: string;
      clearKey: string;
      hasKey: string;
      noKey: string;
      statusOk: string;
      statusFailed: string;
      empty: string;
      modelLabel: string;
      enable: string;
      disable: string;
    };
    hfDriveSection: string;
    hfToken: string;
    hfTokenPlaceholder: string;
    useDriveCache: string;
    driveConsentHint: string;
    driveCachePath: string;
    driveCacheLabel: string;
    driveClientIntro: string;
    driveClientId: string;
    driveClientIdPlaceholder: string;
    driveClientSecret: string;
    driveClientSecretPlaceholder: string;
    driveClientInUse: string;
    driveClientSaveFirst: string;
    driveClientSecretMissing: string;
    driveClientReauth: string;
    driveClientReauthShared: string;
    driveStatusLabel: string;
    driveStatusText: Record<DriveStatus, string>;
    driveConnect: string;
    driveRetry: string;
    driveVerify: string;
    driveAuthPrompt: string;
    driveConfirmAuth: string;
    driveCopyUrl: string;
    guardrailsSection: string;
    dailyCuLimit: string;
    sessionCuLimit: string;
    unlimitedPlaceholder: string;
    serviceLabel: string;
    modelNameLabel: string;
    modelNamePlaceholder: string;
    hfRepoLabel: string;
    gpuLabel: string;
    addModel: string;
    removeModel: string;
    openModelsPage: string;
    openDriveCachePage: string;
    languageLabel: string;
    replayTutorial: string;
    mcpSection: string;
    mcpEnabledTitle: string;
    mcpApprovalTitle: string;
  };
  accounts: {
    sectionTitle: string;
    addAccount: string;
    importCli: string;
    refreshAll: string;
    activeBadge: string;
    switch: string;
    remove: string;
    empty: string;
    activeVmWarning: string;
    dailySpent: string;
    sessionSpent: string;
    lastRefreshed: string;
    oauthTitle: string;
    oauthInstructions: string;
    oauthOpenLink: string;
    oauthCopyUrl: string;
    oauthCompleteLoopback: string;
    oauthAutoWaiting: string;
    oauthRetryWait: string;
    oauthManualLabel: string;
    oauthManualPlaceholder: string;
    oauthManualSubmit: string;
    reauthRequired: string;
    reauthAction: string;
    stopAndSwitch: string;
    cancel: string;
  };
  drive: {
    authRequiredTitle: string;
    authRequiredBody: string;
    authAutoChecking: string;
    authManualFallback: string;
    openUrl: string;
    copyUrl: string;
    copiedUrl: string;
    confirmAuth: string;
    confirming: string;
    noVmHint: string;
    saveFirstHint: string;
    errorTitle: string;
    errorHint: string;
    settingsErrorHint: string;
  };
  onboarding: {
    title: string;
    recheck: string;
    cliLabel: string;
    cliOk: string;
    cliMissing: string;
    cliInstallCmd: string;
    authLabel: string;
    authOk: string;
    authMissing: string;
    openAccounts: string;
    driveLabel: string;
    driveReady: string;
    driveBody: string;
    drivePathLabel: string;
    enableDrive: string;
    enablingDrive: string;
    skipForNow: string;
    dismiss: string;
    settingsCheckBtn: string;
    subtitle: string;
    progress: string;
    allReady: string;
    checking: string;
    cliNext: string;
    copyCmd: string;
    copied: string;
    copyFailed: string;
    tourPrompt: string;
    tourStart: string;
  };
  updates: {
    title: string;
    subtitle: string;
    currentVersion: string;
    latestVersion: string;
    autoCheckLabel: string;
    autoCheckDesc: string;
    checkBtn: string;
    checking: string;
    installBtn: string;
    installing: string;
    upToDate: string;
    noReleasesYet: string;
    availableTitle: string;
    releaseNotes: string;
    viewOnGithub: string;
    lastChecked: string;
    installModeLabel: string;
    topbarPillTitle: string;
    stages: {
      downloading: string;
      verifying: string;
      installing: string;
      restarting: string;
      completed: string;
    };
    installedRestarting: string;
    installedManual: string;
  };
  quickLaunch: {
    title: string;
    tabs: {
      flux: string;
      qwen_vl: string;
      tts_tr: string;
    };
    placeholders: {
      flux: string;
      qwen_vl: string;
      tts_tr: string;
    };
    submitLabels: {
      flux: string;
      qwen_vl: string;
      tts_tr: string;
    };
    fastModeLabel: string;
    fastModeHint: string;
    driveReadyPill: string;
    driveConfiguredPill: string;
    driveSetupPill: string;
    driveConfiguringPill: string;
    fallbackActiveNotice: string;
  };
  toasts: {
    allVmsStopped: string;
    vmsStoppedCount: string;
    accountSwitched: string;
    accountRemoved: string;
    accountAdded: string;
    cliAccountImported: string;
    customModelAdded: string;
    customModelRemoved: string;
    syncFailed: string;
    syncFailedHint: string;
    dismiss: string;
  };
  blender: {
    experimentalBadge: string;
    experimentalHint: string;
    deviceLabel: string;
    versionLabel: string;
    drive: {
      mounted: string;
      notMounted: string;
      syncPending: string;
      unverified: string;
    };
    dirty: { dirty: string; clean: string; unknown: string };
    daemon: { starting: string; ready: string; restarting: string; degraded: string };
    busy: string;
    restoredFrom: string;
    rescueAvailable: string;
    copyCommand: string;
    copyCommandDone: string;
    copyCommandFailed: string;
    skillButton: string;
    shimButton: string;
    shimReinstall: string;
    shimUpdate: string;
    shimRepair: string;
    shimOutdatedHint: string;
    shimBrokenHint: string;
    shimConflictHint: string;
    shimSystemHint: string;
    shimInstalling: string;
    shimInstalled: string;
    shimInstalledNotOnPath: string;
    shimFailed: string;
    openHint: string;
    skill: {
      title: string;
      intro: string;
      loading: string;
      loadFailed: string;
      close: string;
      refresh: string;
      install: string;
      update: string;
      reinstall: string;
      overwrite: string;
      overwriteConfirm: string;
      cancel: string;
      installing: string;
      installedOk: string;
      backupAt: string;
      installedVersion: string;
      bundledVersion: string;
      legacyDuplicate: string;
      duplicateOf: string;
      customPlaceholder: string;
      customHint: string;
      customInvalid: string;
      targets: { claude: string; codex: string; antigravity: string; custom: string };
      states: {
        not_installed: string;
        up_to_date: string;
        update_available: string;
        locally_modified: string;
        managed_externally: string;
        tool_not_installed: string;
        newer_installed: string;
        invalid_path: string;
      };
    };
  };
  errors: {
    authExpired: string;
    activeVmsBlock: string;
    oauthCancelled: string;
    oauthTimeout: string;
    serviceSleeping: string;
    timeout: string;
    connectionRefused: string;
    accountNotFound: string;
    alreadyStopped: string;
    stopFailed: string;
    invalidPort: string;
    portInUse: string;
    workerError: string;
    streamError: string;
    rateLimited: string;
    httpServer: string;
    stopMayRun: string;
    killAllPartial: string;
    duplicateGuard: string;
    updateCheckFailed: string;
    updateDownloadFailed: string;
    updateFileInvalid: string;
    updateNoAsset: string;
    updateUnverified: string;
    updateVerificationFailed: string;
    bindFailed: string;
    oauthConfigMissing: string;
    oauthFailed: string;
    cliTokenMissing: string;
    modelInvalid: string;
    modelNotFound: string;
    updateInstallFailed: string;
    updateSourceDirty: string;
    updateUpToDate: string;
    blenderModelNotAllowed: string;
    blenderGpuMismatch: string;
    driveNotMounted: string;
    skillInstallFailed: string;
    skillManagedExternally: string;
    skillLocallyModified: string;
    cliShimInstallFailed: string;
    workerTokenDeliveryFailed: string;
    hfTokenRequired: string;
    hfTokenInvalid: string;
    hfTokenScopeInsufficient: string;
    hfAccessDenied: string;
    hfRepoNotFound: string;
    hfPreflightFailed: string;
    jobPathNotAllowed: string;
    backupInvalid: string;
    externalEndpointInvalid: string;
    generic: string;
  };
}

export const translations: Record<Language, Translations> = {
  tr: {
    locale: 'tr-TR',
    appName: 'Colab GPU',
    common: {
      loading: 'Yükleniyor…',
      loadingView: '{page} açılıyor…',
      copied: 'Kopyalandı',
      copyFailed: 'Kopyalanamadı',
      cuPerHour: 'CU/sa',
    },
    boot: {
      hint: 'Arka plan servisi başlatılıyor ve ayarlarınız okunuyor.',
      slow: 'Bu normalden uzun sürüyor. Arka plan servisi hâlâ başlıyor olabilir; birkaç saniye daha bekleyin.',
      failedTitle: 'Uygulamanın arka plan servisine ulaşılamadı',
      failedHint: 'Birkaç saniyede bir otomatik olarak yeniden deneniyor. Düzelmezse Colab Dashboard\'u tepsi menüsünden kapatıp yeniden açın.',
      retry: 'Tekrar Dene',
      viewFailedTitle: 'Bu sayfa açılamadı',
      viewFailedBody: 'Uygulamanın bir parçası yüklenemedi; bu genellikle uygulama yeni güncellendiğinde olur. Pencereyi yeniden yüklemek sorunu çözer.',
      reload: 'Yeniden Yükle',
      backToDashboard: 'Kontrol Paneline Dön',
    },
    nav: {
      dashboard: 'Kontrol Paneli',
      chat: 'Sohbet & Görüş',
      flux: 'Görsel Stüdyosu',
      tts: 'Seslendirme',
      router: 'Router & API',
      mcp: 'MCP',
      logs: 'Günlükler',
      settings: 'Ayarlar',
      machines: 'Makineler & Kredi',
      models: 'Modeller',
      driveCache: 'Drive Önbelleği',
      jobs: 'İşler',
      files: 'Dosyalar',
      video: 'Video',
      groupStudios: 'Stüdyolar',
      groupSystem: 'Altyapı',
    },
    files: {
      title: 'Dosyalar',
      hint: 'Yerel, Google Drive ve VM çalışma alanları arasında dosya listeleme ve transfer kuyruğu.',
      source: { local: 'Yerel', drive: 'Drive', vm: 'VM' },
      target: { vm: 'VM', local: 'Yerel', drive: 'Drive' },
      localPath: 'Yerel klasör yolu',
      drivePath: 'Drive klasör yolu',
      vmPath: 'VM klasörü (göreli)',
      serviceLabel: 'Servis',
      rootLabel: 'Kök',
      rootWorkspace: 'workspace',
      rootOutputs: 'outputs',
      load: 'Listele',
      refresh: 'Yenile',
      empty: 'Bu klasörde dosya yok.',
      searchPlaceholder: 'Dosyada ara…',
      selectedCount: '{count} seçili',
      transferSelected: 'Seçilenleri aktar',
      dropHint: 'Hedef kutusuna bırakarak aktarın',
      transferQueue: 'Transfer kuyruğu',
      queueEmpty: 'Henüz transfer yok.',
      cancel: 'İptal',
      destination: 'Hedef',
      presetInputs: 'Girdiler (inputs)',
      presetModels: 'Modeller (models)',
      presetOutputs: 'Çıktılar (outputs)',
      presetCustom: 'Özel klasör',
      driveFolderLabel: 'Drive hedef klasörü',
      serviceNotRunning: 'Servis çalışmıyor',
      errorSelectTarget: 'Önce bir hedef seçin.',
      localTargetHint: 'İndirilen dosyalar bu yerel klasöre yazılır.',
      driveTargetHint: 'VM çıktıları bu Drive klasörüne kaydedilir.',
      transfer: 'Aktar',
      up: 'Üst klasör',
      openFolder: 'Klasörü aç',
      saveToDrive: "Drive'a kaydet",
      },
    connector: {
      title: 'Notebook bağlayıcısı',
      hint: 'CLI yerine Colab not defteri içinde çalışan bağlayıcı ajanını kullanın (tek hesap, beta).',
      backend: 'Colab arka ucu',
      backendCli: 'google-colab-cli (varsayılan)',
      backendConnector: 'Notebook bağlayıcısı',
      runtimeUrl: 'Çalışma zamanı URL’si',
      notebookUrl: 'Not defteri URL’si',
      clientId: 'OAuth istemci kimliği',
      accountSub: 'Bağlı hesap (sub)',
      jwksUrl: 'JWKS URL’si (isteğe bağlı)',
      saveHint: 'Bağlayıcı ayarlarını doğrulamadan önce Kaydet ile uygulayın.',
      tokenLabel: 'Google ID token',
      tokenPlaceholder: 'ID token yapıştırın (gizli kasada saklanır)',
      tokenSave: 'Token kaydet',
      tokenClear: 'Token temizle',
      tokenSet: 'Token kayıtlı',
      tokenMissing: 'Token yok',
      exportNotebook: 'Not defterini dışa aktar',
      exported: 'Not defteri kaydedildi: {path}',
      verify: 'Bağlantıyı doğrula',
      verifying: 'Doğrulanıyor…',
      verified: 'Bağlantı doğrulandı',
      sessions: '{count} oturum',
      loading: 'Bağlayıcı durumu yükleniyor…',
    },
    video: {
      title: 'Video Stüdyosu',
      hint: 'Video worker üzerinden eşzamansız video üretimi.',
      prompt: 'İstem',
      model: 'Model',
      duration: 'Süre (sn)',
      fps: 'FPS',
      width: 'Genişlik',
      height: 'Yükseklik',
      steps: 'Adım',
      seed: 'Tohum',
      generate: 'Video üret',
      generating: 'Üretiliyor…',
      cancel: 'İptal',
      result: 'Sonuç',
      frames: 'Kare',
      actualDuration: 'Gerçek süre',
      download: 'İndir',
      empty: 'Henüz video işi yok.',
    },
    driveCache: {
      title: 'Drive Önbelleği',
      refresh: 'Yenile',
      refreshing: 'Yenileniyor...',
      loading: 'Drive önbelleği taranıyor…',
      openDriveSettings: 'Drive Ayarlarını Aç',
      retry: 'Tekrar Dene',
      disabledTitle: 'Google Drive önbelleği kapalı',
      disabledBody: 'Önbellekteki modelleri görmek ve yönetmek için Ayarlar üzerinden Google Drive önbelleğini etkinleştirin.',
      setupRequiredTitle: 'Masaüstü Drive bağlantısı gerekli',
      setupRequiredBody: 'Önbellekteki depoları listelemek ve yönetmek için Drive ayarlarından Google Drive oturumunu bağlayın.',
      emptyTitle: 'Drive önbelleğinde henüz model yok.',
      emptyPath: 'Klasör: {path}',
      noMatchesTitle: 'Filtreyle eşleşen depo bulunamadı.',
      clearFilters: 'Filtreleri Temizle',
      cacheUsageLabel: 'Önbellek Kullanımı',
      driveQuotaLabel: 'Google Drive Kotası',
      quotaUnavailable: 'Kota bilgisi alınamadı',
      quotaFree: '{free} GB boş',
      repoCount: '{count} depo',
      fileCount: '{count} dosya',
      searchPlaceholder: 'Model veya dosya yolu ara',
      clearSearch: 'Aramayı temizle',
      filterAll: 'Tümü',
      sortLabel: 'Sıralama',
      sortOptions: {
        size_desc: 'Boyut (Büyükten küçüğe)',
        size_asc: 'Boyut (Küçükten büyüğe)',
        name_asc: 'Ad (A-Z)',
        name_desc: 'Ad (Z-A)',
        status: 'Durum (Önce sorunlular)',
        modified_desc: 'Son değişiklik',
      },
      status: {
        verified: 'Doğrulandı',
        partial: 'Kısmi',
        unverified: 'Doğrulanmamış',
        mismatch: 'Uyuşmazlık',
      },
      statusNotes: {
        verified: 'Dosya yolları ve boyutları kayıtlarla eşleşiyor. Dosya içeriği kontrol edilmedi.',
        partial: 'Tamamlanmamış indirme dosyaları içeriyor.',
        unverified: 'Doğrulama için gereken dosya listesi bulunamadı.',
        mismatch: 'Dosya listesi okunamadı veya dosyalar kayıtlarla eşleşmiyor.',
      },
      expandFiles: 'Dosyaları göster',
      collapseFiles: 'Dosyaları gizle',
      colPath: 'Yol',
      colSize: 'Boyut',
      colModified: 'Değiştirilme',
      noFiles: 'Listelenen dosya yok.',
      trashAction: 'Çöp Kutusuna Taşı',
      inUse: 'Servis etkin',
      notRemovable: 'Korumalı',
      trashModalTitle: 'Önbellekteki depo Çöp Kutusuna taşınsın mı?',
      trashModalBody: '{repo} ({size}, {files}) Google Drive Çöp Kutusuna taşınacak.',
      trashRedownloadWarning: 'Modelin yeniden indirilmesi gerekebilir. Çöp kutusundaki dosyalar Drive kotasında yer kaplar.',
      trashCancel: 'Vazgeç',
      trashConfirm: 'Çöp Kutusuna Taşı',
      trashing: 'Taşınıyor...',
      trashedToast: '{repo} Google Drive Çöp Kutusuna taşındı.',
    },
    models: {
      title: 'Modeller',
      addModel: 'Model Ekle',
      editModel: 'Modeli Düzenle',
      closeWizard: 'Kapat',
      search: 'Model veya konum ara',
      emptyTitle: 'Eşleşen model yok.',
      emptyDrive: 'Bu servis için Google Drive’dan eklenmiş model yok.',
      clear: 'Filtreleri temizle',
      locked: 'Modeli değiştirmek için servisi durdurun.',
      allLanguages: 'Tüm diller',
      unknownLanguage: 'Dil belirtilmemiş',
      languageSpecific: 'Dile özgü',
      multilingual: 'Çok dilli',
      pickModel: 'Bu dil için bir model seçin',
      modelLanguage: 'Modelin dili',
      variant: 'Dile göre ayrı model',
      filterAll: 'Tümü',
      useModel: 'Seç',
      activeBadge: 'Seçili',
      editAction: 'Düzenle',
      removeAction: 'Sil',
      bilgeWarning: 'Herkese açık demo veya API yayımlamadan önce atıf, marka ve adlandırma şartlarını inceleyin. TÜBİTAK onayı izlenimi vermeyin.',
      bilgeTerms: 'Bilge lisansı',
      bilgeGemma: 'Gemma koşulları da geçerlidir.',
      sourceHf: 'Hugging Face',
      sourceDrive: 'Google Drive',
      formats: {
        transformers_safetensors: 'Transformers Safetensors',
        diffusers_safetensors: 'Diffusers Safetensors',
        vits_safetensors: 'VITS Safetensors',
        piper_onnx: 'Piper ONNX',
        unknown: 'Özel',
      },
      formatHints: {
        qwen_vl: 'config.json + .safetensors (Python kodu ve pickle kapalı)',
        flux: 'model_index.json + .safetensors (Python kodu ve pickle kapalı)',
        tts_tr: 'VITS (config.json + .safetensors) veya Piper (.onnx + .onnx.json)',
      },
      wizard: {
        stepsLabel: 'Model ekleme adımları',
        stepService: 'Servis ve Kaynak',
        stepSource: 'Konum ve Doğrulama',
        stepDetails: 'Ayrıntılar',
        stepReview: 'Özet',
        chooseService: 'Hedef Servis',
        chooseSource: 'Model Kaynağı',
        hfRepoLabel: 'Hugging Face Repo ID',
        hfRepoPlaceholder: 'org/model-adi',
        drivePathLabel: 'Google Drive Yolu',
        drivePathPlaceholder: '/content/drive/MyDrive/models/modelim',
        validate: 'Doğrula',
        validating: 'Doğrulanıyor...',
        validatedOk: 'Desteklenen güvenli format doğrulandı',
        safetyBadge: 'Güvenli ağırlıklar',
        filesMatched: '{count} dosya',
        gatedNotice: 'Bu repo Hugging Face erişim tokenı gerektirir.',
        openHfSettings: 'Hugging Face ayarlarını aç',
        openDriveSettings: 'Google Drive ayarlarını aç',
        driveNotConnected: 'Drive dosyalarını gezmek ve doğrulamak için Google Drive bağlantısını tamamlayın.',
        driveBrowseLabel: 'Google Drive Dosyaları',
        driveRoot: 'MyDrive',
        driveUp: 'Üst klasör',
        driveRefresh: 'Yenile',
        driveEmptyFolder: 'Bu klasör boş.',
        driveSelectFolder: 'Seç',
        driveSelectCurrent: 'Bu klasörü doğrula',
        driveSelectFile: 'Dosyayı doğrula',
        driveLoading: 'Drive içeriği okunuyor...',
        displayName: 'Görünen Ad',
        displayNamePlaceholder: 'Örn: Özel Qwen Modelim',
        recommendedGpu: 'Önerilen GPU',
        estimatedVram: 'Tahmini VRAM (GB)',
        noSuitableSingleGpu: 'Uygun tek Colab GPU\'su yok (~{vram} GB VRAM gerekir, en yüksek kapasite G4 96 GB).',
        supportsVision: 'Görsel giriş (Vision) destekler',
        supportsImageReference: 'Referans görsel destekler',
        defaultVoice: 'Varsayılan Ses',
        defaultVoicePlaceholder: 'Opsiyonel (örn: tr_TR-custom)',
        requiresHfToken: 'Hugging Face token gerektirir',
        reviewService: 'Servis',
        reviewSource: 'Kaynak',
        reviewLocation: 'Konum',
        reviewFormat: 'Format',
        reviewHardware: 'Donanım',
        selectOnSave: 'Kaydettikten sonra bu servisin aktif modeli yap',
        back: 'Geri',
        next: 'İleri',
        save: 'Modeli Kaydet',
        saving: 'Kaydediliyor...',
        editStep: 'Düzenle',
        rejections: {
          unsupported_service: 'Bu servis özel modelleri desteklemez.',
          invalid_hf_repo: 'Geçerli bir Hugging Face repo kimliği girin (ör. org/model-adi).',
          invalid_drive_path: 'Geçerli bir /content/drive/MyDrive/ alt yolu girin.',
          drive_not_connected: 'Google Drive bağlı değil. Önce Ayarlar → Model erişimi bölümünden bağlayın.',
          not_found: 'Belirtilen model konumu bulunamadı.',
          hf_auth_required: 'Bu repo özel veya izin gerektiriyor. Hugging Face tokenınızı doğrulayın.',
          arbitrary_code_blocked: 'Özel modellerde çalıştırılabilir kod (.py vb.) güvenlik nedeniyle engellendi.',
          unsafe_weights_blocked: 'Güvensiz pickle ağırlıkları (.bin, .pt, .pth, .ckpt, .pkl) kabul edilmez. Safetensors veya ONNX kullanın.',
          unsupported_format: 'Seçili servis için desteklenen güvenli format bulunamadı.',
          network_error: 'Kaynak doğrulanamadı. Bağlantıyı kontrol edip tekrar deneyin.',
        },
      },
    },
    machines: {
      title: 'Makineler & Kredi',
      subtitle: 'Hesaptaki tüm açık Colab makineleri — bu uygulama dışında açılanlar dahil.',
      countOne: '{count} makine',
      countMany: '{count} makine',
      accountFilter: 'Hesap filtresi',
      allAccounts: 'Tüm hesaplar',
      activeAccountTag: 'aktif',
      readOnly: 'Salt okunur',
      readOnlyHint: 'Bu makine şu an aktif olmayan bir hesaba ait. Durdurmak için Ayarlar → Hesaplar\'dan o hesaba geçin.',
      noMachinesInAccount: 'Bu hesapta açık makine yok.',
      refresh: 'Yenile',
      lastUpdated: 'Son güncelleme',
      empty: 'Şu anda açık makine yok.',
      listError: 'Makine listesi alınamadı',
      listErrorHint: 'İnternet bağlantınızı ve Ayarlar → Hesaplar\'da bir Colab hesabının bağlı olduğunu kontrol edip Yenile\'ye basın.',
      loadingHint: 'Bu hesaptaki tüm açık Colab makineleri soruluyor; genellikle birkaç saniye sürer.',
      request: {
        title: 'Modelsiz makine iste',
        hint: 'Model seçmeden GPU kapasitesi aranır; makine gelince Kontrol Paneli\'nden bir servisi ona kurabilirsiniz. Boştaki makine de CU harcar.',
        gpu: 'GPU',
        fallbacks: 'Yedek GPU\'lar',
        start: 'Makine İste',
        cancel: 'Talebi İptal Et',
        dismiss: 'Tamam',
        searching: '{gpu} makinesi aranıyor',
        ready: 'Makine hazır: {gpu} ({name})',
        readyHint: 'Kontrol Paneli\'nde bir servisin "Makine" alanından seçip modeli kurun. Kullanılmazsa {time} itibarıyla otomatik kapatılır.',
        failed: 'Makine talebi başarısız oldu',
        cancelled: 'Makine talebi iptal edildi.',
      },
      origin: { dashboard: 'Uygulama', cli: 'CLI', external: 'Harici' },
      originHint: {
        dashboard: 'Bu uygulamanın başlattığı servis makinesi',
        cli: 'Bu bilgisayarda colab CLI ile başka bir adla açılmış',
        external: 'Tarayıcı notebook’u veya başka bir cihaz/araç tarafından açılmış',
      },
      unnamed: 'İsimsiz runtime',
      uptime: 'Açık kalma',
      uptimeSeen: 'en az (ilk görülmeden beri)',
      stop: 'Durdur',
      stopping: 'Durduruluyor…',
      confirmTitle: 'Makine durdurulsun mu?',
      confirmBody: 'makinesi kapatılacak; üzerindeki çalışan işler ve kaydedilmemiş veriler kaybolur.',
      confirmExternal: 'Bu makine bu uygulama dışında açılmış (ör. tarayıcıdaki bir notebook). O notebook’un runtime’ı kesilecek.',
      confirmYes: 'Evet, durdur',
      cancel: 'Vazgeç',
      liveLoad: 'Canlı yük',
      estimatedRate: 'tahmini',
      idleCost: 'boşta',
      liveLoadHint: 'GPU, VRAM, RAM ve disk kullanımını çalışan notebook’lara veya işlemlere dokunmadan okur. Bu sayfa kapalıyken ölçüm yapılmaz.',
      loadPending: 'Yük ölçülüyor…',
      loadError: 'Yük ölçülemedi',
      loadFirstHint: 'İlk ölçüm birkaç saniye sürebilir.',
      loadUpdating: 'güncelleniyor…',
      loadOff: 'Canlı yük kapalı — açmak için üstteki “Canlı yük” anahtarını kullanın.',
      loadStale: 'eski veri',
      retry: 'Tekrar dene',
      updating: 'Güncelleniyor…',
      secondsShort: 'sn',
      gpuUtil: 'GPU',
      vram: 'VRAM',
      cpu: 'CPU',
      ram: 'RAM',
      disk: 'Disk',
      temp: 'Sıcaklık',
      power: 'Güç',
      loadAvg: 'Yük ort.',
      sampled: 'ölçüm',
      creditTitle: 'Kredi (CU) tüketimi',
      balance: 'Bakiye',
      rateNow: 'Anlık hız',
      spentInRange: 'Bu aralıkta harcanan',
      timeLeft: 'Bu hızla biter',
      peakRate: 'Tepe hız',
      avgRate: 'Ort. harcama',
      topups: 'Yüklenen',
      range: { '24h': '24 saat', '7d': '7 gün', '30d': '30 gün' },
      balanceChart: 'Bakiye (CU)',
      spendChart: 'Harcama (CU / dönem)',
      noHistory: 'Henüz yeterli geçmiş yok. Uygulama açıkken CU bakiyesi düzenli kaydedilir; grafik birkaç ölçümden sonra dolar.',
      trackingSince: 'Takip başlangıcı',
      showTable: 'Tablo görünümü',
      hideTable: 'Tabloyu gizle',
      colTime: 'Dönem',
      colSpent: 'Harcanan',
      colTopup: 'Yüklenen',
      colPeak: 'Tepe hız',
      colMachines: 'Maks. makine',
      perHour: '/sa',
      vmCountOne: '{count} VM',
      vmCountMany: '{count} VM',
      unitDay: 'g',
      unitHour: 'sa',
      unitMinute: 'dk',
      notSampled: 'Ölçülmüyor',
      externalNotebook: 'Harici notebook',
    },
    tray: {
      title: 'Açık Makineler ve Kaynaklar',
      refresh: 'Yenile',
      openApp: 'Uygulamayı Aç',
      balance: 'Kredi Bakiyesi',
      burnRate: 'Harcama Hızı',
      idle: 'Boşta',
      loading: 'Makineler yükleniyor…',
      emptyTitle: 'Açık makine yok',
      emptyBody: 'Bir servis veya Colab oturumu başlattığınızda kaynak kullanımı burada canlı görünür.',
    },
    topbar: {
      cuBalance: 'CU',
      burnRate: 'Hız',
      activeVms: 'VM',
      activeVmsBreakdown:
        'Hesapta {total} aktif makine: {own} tanesini bu uygulama başlattı, {other} tanesi uygulama dışından',
      apiUrl: 'API',
      routerEndpoints: 'Yönlendirici Adresleri',
      openaiRouter: 'OpenAI Uyumlu',
      anthropicRouter: 'Anthropic Uyumlu',
      compatRouter: 'Uyumlu (/v1)',
      snippetsBtn: 'Örnekler',
      copied: 'Kopyalandı',
      shutdownTrigger: 'VM Durdur',
      shutdownMenuTitle: 'Çalışan VM\'ler',
      shutdownAllOption: 'Tüm VM\'ler',
      shutdownSelectedBtn: 'Seçilenleri Durdur',
      shutdownConfirmTitle: 'VM\'leri durdur',
      shutdownConfirmBody:
        'Seçilen Google Colab oturumları ve SSH tünelleri sonlandırılır:',
      shutdownConfirmBtn: 'Durdurmayı Onayla',
      trayKillAllWarning: 'Devam eden işler kesilecek ve kaydedilmemiş veriler kaybolabilir. Bekleyen makine istekleri ve Drive yetkilendirmesi iptal edilecek.',
      trayKillAllBody: 'Panelin yönettiği tüm VM’ler durdurulacak.',
      trayQuitConfirmTitle: 'Colab Dashboard’dan çıkılsın mı?',
      trayQuitConfirmBody: 'Yerel bağlantılar kapanacak ve devam eden istekler kesilebilir.',
      trayQuitConfirmWarning: 'Uygulamadan çıkmak VM’leri durdurmaz. Açık kalan VM’ler kredi tüketmeye devam edebilir.',
      trayQuitConfirmBtn: 'Çık',
      cancel: 'İptal',
      tutorialTooltip: 'Rehber',
      refreshUsage: 'CU bilgisini yenile',
      mockMode: 'Tarayıcı önizlemesi (örnek veri)',
      tourMenuTitle: 'Rehber Bölümleri',
      tourResetAll: 'Tüm Rehberi Sıfırla',
      setupChecklist: 'Kurulum Listesi',
      tipsOff: 'Tüm İpuçlarını Kapat',
      dailyShort: 'Günlük',
      sessionShort: 'Oturum',
      lastRefreshed: 'Son güncelleme',
      guardrailTriggered: 'CU Limiti Aşıldı',
      guardrailDaily: 'Günlük CU sınırı aşıldı ({spent} / {limit} CU)',
      guardrailSession: 'Oturum CU sınırı aşıldı ({spent} / {limit} CU)',
      noAccount: 'Hesap yok',
      switchAccount: 'Hesap değiştir',
      switchVmWarning: 'Hesap değiştirmek için önce çalışan VM\'leri durdurun.',
      manageAccounts: 'Hesapları Yönet',
      addAccount: 'Hesap Ekle',
      refreshAccountsUsage: 'CU Yenile',
      stopAndSwitch: 'Servisleri durdur ve geç',
      reauthNeeded: 'Yeniden giriş',
    },
    status: {
      sleeping: 'Uyuyor',
      starting: 'Başlatılıyor',
      running: 'Çalışıyor',
      stopping: 'Durduruluyor',
      error: 'Hata',
    },
    bootStages: {
      idle: 'Beklemede',
      checking_access: 'Erişim kontrol ediliyor',
      provisioning_vm: 'VM açılıyor',
      mounting_drive: 'Drive bağlanıyor',
      uploading_worker: 'Worker yükleniyor',
      installing_deps: 'Paketler kuruluyor',
      downloading_model: 'Model indiriliyor',
      loading_model: 'Model GPU\'ya yükleniyor',
      opening_tunnel: 'SSH tüneli açılıyor',
      health_check: 'Sağlık kontrolü',
      ready: 'Hazır',
      error: 'Hata',
    },
    wake: {
      sleepingAuto: 'Servis uyuyor. İstek gönderildiğinde VM otomatik açılır.',
      sleepingManual: 'Servis uyuyor ve otomatik uyandırma kapalı.',
    },
    services: {
      errorHint: 'Ayrıntıların tamamı Günlükler sayfasında. Yeniden denemek için Başlat\'a basın ya da yukarıdan başka bir GPU seçin.',
      errorHintRunning: 'VM hâlâ çalışıyor ve CU harcıyor olabilir. Üst çubuktaki VM Durdur düğmesiyle ya da Makineler & Kredi sayfasından durdurun; ayrıntılar Günlükler\'de.',
      openHfSettings: 'Hugging Face ayarlarını aç',
      openHfModelPage: 'Hugging Face model sayfasını aç',
      openAccountSettings: 'Hesap ayarlarını aç',
      qwen_vl: { title: 'Sohbet & Görüş' },
      flux: { title: 'Görsel Stüdyosu' },
      tts_tr: { title: 'Seslendirme' },
      blender: { title: 'Blender 3D' },
      model: 'Model',
      gpu: 'GPU',
      highRam: 'Yüksek RAM',
      gpuBusy: 'meşgul',
      retryGpus: 'Yedek GPU\'lar',
      retryNone: 'Yok',
      retryGpusHint: 'Seçtiğiniz GPU\'da kapasite yoksa yalnızca burada işaretlediklerinize geçilir.',
      retryAskRemember: 'Sonraki başlatmalarda da kullan',
      retryOnceActive: 'Yalnızca bu başlatma için ayrıca deneniyor: {gpus}',
      where: 'Nerede çalışsın',
      whereMachines: 'Açık makineler (hemen başlar)',
      whereNew: 'Yeni makine iste',
      newMachineSettings: 'Yeni makine seçenekleri',
      highRamUnsupported: '{gpu} desteklemiyor',
      retryAskTitle: '{gpu} şu an müsait değil; beklemeye devam ediliyor.',
      retryAskHint: 'İsterseniz başka bir GPU da denensin (CU maliyeti farklı olabilir):',
      retryAskAdd: '{gpu} ({vram} GB) de dene',
      machineFreeVram: '{free} GB boş',
      machineHint: 'Model, zaten açık olan bu makineye kurulur; yeni makine beklenmez. Servisi durdurmak makineyi de kapatır.',
      machineHintExternal: 'Bu makine uygulama dışında açılmış. Üzerinde çalışan not defteri varsa VRAM\'i paylaşır; servisi durdurmak makineyi de kapatır.',
      startOnMachine: 'Bu Makinede Başlat',
      idleRemaining: 'Kapanmaya kalan',
      idleSleeping: 'Boşta kapanma',
      start: 'Başlat',
      stop: 'Durdur',
      starting: 'Başlatılıyor',
      stopping: 'Durduruluyor',
      openPlayground: 'Aç',
      hfTokenTag: 'HF Token',
      driveSourceTag: 'Drive',
      uncensoredTag: 'Sansürsüz',
      standardTag: 'Resmî',
      driveStatus: {
        disabled: 'Drive: Kapalı',
        configured: 'Drive: Bağlantı bekliyor',
        mounting: 'Drive: Bağlanıyor',
        auth_required: 'Drive: Yetki Gerekli',
        mounted: 'Drive: Bağlı',
        error: 'Drive: Hata',
        off: 'Drive: Kapalı',
      },
      resources: {
        panelTitle: 'Aktif VM Kaynakları',
        collecting: 'Kaynak bilgisi alınıyor...',
        gpu: 'GPU',
        vram: 'VRAM',
        ram: 'RAM',
        disk: 'Disk',
        cpu: 'CPU',
        coresUnit: 'çekirdek',
      },
    },
    dashboard: {
      title: 'Servisler',
      apiSnippets: 'API ve CLI Örnekleri',
      logsTitle: 'Canlı Konsol',
      logsAll: 'Tümü',
      logsClear: 'Temizle',
      logsEmpty: 'Kayıt yok.',
      logsAutoScroll: 'Otomatik kaydır',
      logsExpand: 'Genişlet',
      logsCollapse: 'Daralt',
    },
    snippets: {
      title: 'API ve CLI Örnekleri',
      copy: 'Kopyala',
      copied: 'Kopyalandı',
      chatTab: 'Sohbet',
      fluxTab: 'Görsel',
      ttsTab: 'Seslendirme',
      codexTab: 'Codex',
      claudeTab: 'Claude Code',
      codexEnvLabel: 'Ortam Değişkenleri (Bash)',
      codexConfigLabel: '~/.codex/config.toml',
      claudeCliLabel: 'Claude Code CLI',
      claudeSdkLabel: 'Python (anthropic SDK)',
    },
    logsPage: {
      title: 'Günlükler ve Tanılama',
      serviceFilter: 'Servis',
      levelFilter: 'Seviye',
      searchPlaceholder: 'Günlüklerde ara...',
      allServices: 'Tüm Servisler',
      allLevels: 'Tüm Seviyeler',
      systemService: 'Sistem',
      pauseScroll: 'Kaydırmayı Durdur',
      resumeScroll: 'Kaydırmayı Sürdür',
      clear: 'Temizle',
      empty: 'Filtreye uyan kayıt bulunamadı.',
      emptyNoLogsTitle: 'Henüz kayıt yok',
      emptyNoLogs: 'Servis açılışları, istekler, GPU geçişleri ve hatalar oluştukça burada görünür. Etkinlik görmek için bir servis başlatın veya istek gönderin.',
      resetFilters: 'Filtreleri temizle',
      exportTitle: 'GitHub Issue / PR Dışa Aktarma',
      formatLabel: 'Format',
      formatLog: 'Düz Günlük (.log)',
      formatJson: 'Yapısal JSON (.json)',
      formatMarkdown: 'GitHub Issue (.md)',
      saveFile: 'Dosyaya Kaydet',
      copyClipboard: 'Panoya Kopyala',
      savedTo: 'Kaydedildi:',
      copiedClipboard: 'Panoya kopyalandı',
      redactedCount: 'gizli alan/yol maskelendi',
      loadOlder: 'Daha eski kayıtları yükle ({count})',
    },
    tour: {
      back: 'Geri',
      next: 'İleri',
      gotIt: 'Anladım',
      skip: 'Atla',
      skipAll: 'Tüm ipuçlarını atla',
      close: 'Turu kapat',
      skippedToast: 'Tur atlandı. Sağ üstteki ? menüsünden istediğiniz zaman yeniden açabilirsiniz.',
      skippedAllToast: 'İpuçları tüm sayfalarda kapatıldı. Turları ? menüsünden veya Ayarlar\'dan yeniden açabilirsiniz.',
      progress: '{total} sayfa turundan {done} tanesi görüldü',
      sections: {
        dashboard: 'Kontrol Paneli',
        chat: 'Sohbet & Görüş',
        flux: 'Görsel Stüdyosu',
        tts: 'Seslendirme',
        mcp: 'MCP',
        logs: 'Günlükler',
        settings: 'Ayarlar',
      },
    },
    chat: {
      title: 'Sohbet & Görüş',
      messageLabel: 'Mesaj',
      newChat: 'Yeni Sohbet',
      untitledChat: 'Yeni Sohbet',
      threadsToggle: 'Sohbetler',
      rename: 'Yeniden Adlandır',
      deleteChat: 'Sil',
      clear: 'Temizle',
      stopStream: 'Durdur',
      placeholder: 'Mesaj yazın veya görsel bırakın (Enter: gönder, Shift+Enter: yeni satır)',
      send: 'Gönder',
      attachImage: 'Görsel Ekle',
      dropHint: 'Görseli bırakın',
      emptyState: 'Metin yazın veya analiz için görsel ekleyin.',
      emptyTitle: 'Sohbete başlayın',
      emptyWakeHint: 'İlk mesaj Colab üzerindeki VM\'i uyandırır; model yüklenirken birkaç dakika sürebilir ve CU harcar. Sonraki yanıtlar boşta kapanma süresi dolana kadar hızlı gelir.',
      streaming: 'Yanıt alınıyor...',
      systemPrompt: 'Sistem mesajı (opsiyonel)',
      systemPromptToggle: 'Sistem',
      temperature: 'Sıcaklık',
      maxTokens: 'Maks. Token',
      thinkingLabel: 'Düşünme Süreci',
      stopped: 'Yanıt durduruldu.',
      imageAttached: 'Görsel',
      loadOlder: 'Daha eski mesajları yükle ({count})',
    },
    router: {
      title: 'API Router (OpenAI & Anthropic)',
      authSection: 'Port ve API Anahtarı',
    },
    mcp: {
      title: 'MCP Denetim ve Bağlantı',
      enabledLabel: 'MCP Sunucusu',
      portLabel: 'MCP Portu',
      applyPort: 'Uygula',
      approvalModeLabel: 'Çalıştırma Modu',
      modeDirect: 'Doğrudan Çalıştır',
      modeApproval: 'Onay İste',
      httpEndpoint: 'HTTP /mcp',
      stdioCommand: 'Stdio Komutu',
      copySnippet: 'mcp_config.json Kopyala',
      snippetCopied: 'Kopyalandı',
      showSnippet: 'Yapılandırmayı Göster',
      hideSnippet: 'Yapılandırmayı Gizle',
      pendingTitle: 'Onay Bekleyen Çağrılar',
      approve: 'Onayla',
      reject: 'Reddet',
      auditTitle: 'MCP Çağrı Kayıtları',
      allTools: 'Tüm Araçlar',
      allStatuses: 'Tüm Durumlar',
      clearAudit: 'Temizle',
      emptyAudit: 'Henüz MCP çağrısı kaydedilmedi.',
      emptyAuditTitle: 'Henüz bir ajan bağlanmadı',
      emptyAuditHint: 'Yukarıdaki HTTP /mcp adresini veya mcp_config.json örneğini Claude Code, Codex ya da başka bir MCP istemcisine ekleyin. Ajanın yaptığı her araç çağrısı burada canlı görünür.',
      emptyAuditDisabled: 'MCP sunucusu kapalı. Ajanların GPU servislerini kullanabilmesi için yukarıdan açın.',
      emptyFiltered: 'Bu filtrelere uyan çağrı yok.',
      resetFilters: 'Filtreleri temizle',
      argumentsLabel: 'Argümanlar',
      resultLabel: 'Sonuç',
      replayLabel: 'Yeniden Çalıştırma Tarifi',
      rejectedByUser: 'Kullanıcı tarafından reddedildi.',
      approvalTimedOut: 'Onay süresi doldu; çağrı çalıştırılmadı.',
      status: {
        pending_approval: 'Onay Bekliyor',
        running: 'Çalışıyor',
        completed: 'Tamamlandı',
        rejected: 'Reddedildi',
        error: 'Hata',
      },
    },
    flux: {
      title: 'Görsel Stüdyosu',
      promptLabel: 'İstem (Prompt)',
      promptPlaceholder: 'Örn: Cinematic cyberpunk Istanbul skyline at dusk, neon reflections',
      negativeLabel: 'Negatif İstem (Opsiyonel)',
      negativePlaceholder: 'Örn: blurry, low quality, watermark',
      sizeLabel: 'Çözünürlük',
      stepsLabel: 'Adım',
      seedLabel: 'Seed',
      seedPlaceholder: 'Rastgele',
      loraLabel: 'LoRA Repo (Opsiyonel)',
      loraPlaceholder: 'kullanici/model-lora',
      generate: 'Üret',
      generating: 'Üretiliyor...',
      downloadPng: 'PNG İndir',
      emptyGallery: 'Üretilen görseller burada listelenir.',
      emptyGalleryTitle: 'Henüz görsel yok',
      emptyGalleryHint: 'Soldaki alana bir istem yazıp Üret\'e basın. İlk görsel GPU\'yu uyandırıp modeli yüklediği için sonrakilerden uzun sürer.',
      modelLabel: 'Model',
      historyTitle: 'Üretim Geçmişi',
      clearHistory: 'Temizle',
      reusePrompt: 'Tekrar Kullan',
      deleteImage: 'Sil',
      refImagesLabel: 'Referans Görseller',
      removeRef: '{name} görselini kaldır',
      refDropHint: 'Sürükleyip bırakın veya dosya seçin',
      refBrowse: 'Dosya Seç',
      refLimitError: 'En fazla {max} referans görsel eklenebilir.',
      refSizeError: 'Her dosya en fazla {mb} MB olabilir.',
      refTypeError: 'Yalnızca PNG, JPG veya WebP görseller desteklenir.',
      invalidImageResponse: 'Sunucu görsel yerine geçersiz bir yanıt döndürdü. Tekrar deneyin.',
      fileReadError: '{name} dosyası okunamadı.',
    },
    tts: {
      title: 'Seslendirme',
      modelLabel: 'Model',
      languageLabel: 'Dil',
      voiceLabel: 'Ses',
      formatLabel: 'Format',
      textLabel: 'Metin',
      textPlaceholder: 'Seslendirilecek metni yazın...',
      presetsLabel: 'Örnek Metinler',
      cloneLabel: 'Referans Ses (Klonlama)',
      cloneHint: '6-15 sn WAV/MP3 yükle',
      cloneUploaded: 'Yüklendi',
      cloneClear: 'Kaldır',
      cloneSupported: 'Destekler',
      refTextLabel: 'Referans Metin (İsteğe Bağlı)',
      refTextPlaceholder: 'Referans kayıtta konuşulan metni yazın...',
      refAudioRequired: 'Bu model ses üretmek için referans ses kaydı gerektirir.',
      unsupportedLanguage: 'Seçili dil bu model tarafından desteklenmiyor.',
      synthesize: 'Seslendir',
      synthesizing: 'Üretiliyor...',
      downloadAudio: 'İndir',
      playAudio: 'Oynat',
      stopAudio: 'Durdur',
      nativePlaybackNotice: 'Yerleşik ses oynatıcı için gst-plugins-good eksik; klipler sistem oynatıcısı ({player}) ile oynatılır.',
      noPlaybackNotice: 'Yerleşik ses oynatıcı için gst-plugins-good eksik ve sistem oynatıcısı bulunamadı; klipleri indirerek dinleyebilirsiniz.',
      historyTitle: 'Üretilen Sesler',
      emptyHistory: 'Üretilen ses klipleri burada listelenir.',
      emptyHistoryTitle: 'Henüz ses klibi yok',
      emptyHistoryHint: 'Metni yazın, model, dil ve ses seçip Seslendir\'e basın. İlk istek GPU\'yu uyandırır ve birkaç dakika sürebilir.',
      presets: [
        'Merhaba, bugün Google Colab GPU üzerinde çalışan çok dilli ses sentezleme modelini test ediyoruz.',
        'İstanbul Boğazı kıyısında akşam güneşi batarken martıların sesi duyuluyordu.',
        'Yerel OpenAI uyumlu API üzerinden farklı ses modellerini ve dilleri tek tıkla değiştirebilirsiniz.',
      ],
    },
    jobs: {
      title: 'İşler',
      tabs: { logs: 'Günlükler', sessions: 'Oturumlar', history: 'Geçmiş' },
      refresh: 'Yenile',
      emptyTitle: 'İş günlüğü bulunamadı',
      emptyBody: 'Ayarlar’daki klasörlere .log, .out veya .err dosyası yazıldığında burada görünür.',
      noSessions: 'Henüz oturum geçmişi yok',
      state: {
        failed: 'Başarısız',
        stalled: 'Sessiz',
        running: 'Çalışıyor',
        finished: 'Bitti',
        quiet: 'Yeni çıktı yok',
      },
      progress: 'İlerleme',
      eta: 'Kalan',
      speed: 'Hız',
      silent: 'Sessizlik',
      session: 'Makine',
      metrics: 'Metrikler',
      lastError: 'Son hata',
      jumpToError: 'Son hataya git',
      selectJob: 'Bir iş seçin',
      noLogSelected: 'Günlüğü görmek için bir iş seçin.',
      noMetrics: 'Bu iş için grafiklenecek metrik yok.',
      searchJobs: 'İşlerde ara...',
      logTitle: 'Günlük',
      runsSummary: 'Koşular',
      machineHours: 'Makine-saati (7 gün)',
      spendToday: 'Bugün',
      spend30d: '30 gün',
      sessionsTitle: 'Oturum geçmişi',
      sessionsEmpty: 'Henüz oturum geçmişi yok.',
      eventsEmpty: 'Bu oturum için kayıt yok.',
      eventCode: 'Kod',
      eventOutput: 'Çıktı',
      eventError: 'Hata',
      eventImages: 'görsel',
      ledgerEmpty: 'Henüz kayıtlı görev yok.',
      ledgerFilterAll: 'Tümü',
      ledgerFilterFailed: 'Başarısızlar',
      ledgerRetry: 'Yeniden dene',
      ledgerRetrying: 'Deneniyor...',
      ledgerEvents: 'Aşamalar',
      ledgerStatus: {
        queued: 'Sırada',
        running: 'Çalışıyor',
        succeeded: 'Başarılı',
        failed: 'Başarısız',
        cancelled: 'İptal',
        interrupted: 'Kesildi',
        needs_attention: 'İlgi gerekli',
      },
      ledgerKind: { service_start: 'Servis başlat', service_stop: 'Servis durdur', image: 'Görsel' },
    },
    attention: {
      title: 'Dikkat gerektirenler',
      allClear: 'Her şey yolunda.',
      critical: 'Kritik',
      warning: 'Uyarı',
      copyCommand: 'Komutu kopyala',
      kinds: {
        orphan: 'CLI kaydı yok',
        runway: 'Kredi azalıyor',
        idle: 'Boşta',
        stalled: 'Sessiz iş',
        failed: 'Başarısız koşu',
      },
    },
    palette: {
      placeholder: 'Sayfa, makine veya iş ara...',
      pages: 'Sayfalar',
      noResults: 'Sonuç yok',
      hint: 'Ctrl/⌘ K ile aç, Esc ile kapat',
    },
    settings: {
      sections: {
        general: 'Genel',
        access: 'Model erişimi',
        accounts: 'Hesaplar',
        models: 'Modeller',
        api: 'API ve MCP',
        updates: 'Güncellemeler',
        alerts: 'Uyarılar',
      },
      alerts: {
        title: 'Uyarılar ve yedekleme',
        idleLabel: 'Boşta uyarı eşiği',
        stallLabel: 'Sessiz iş eşiği',
        runwayLabel: 'Kredi uyarı eşiği',
        logDirsLabel: 'İş günlüğü klasörleri',
        logDirsHint: 'colab run çıktılarını bu klasörlere yönlendirin (her satır bir klasör).',
        addDir: 'Klasör ekle',
        removeDir: 'Kaldır',
        backupTitle: 'Yedekleme',
        backupBody: 'Ayarlar, kredi geçmişi ve sohbetler tek dosyaya yedeklenir. API anahtarları ve hesap oturumları yedeğe girmez.',
        exportBackup: 'Yedek oluştur',
        importPathLabel: 'Yedek dosyası',
        importPathHint: 'Geri yüklenecek .json dosyasının yolu',
        importBackup: 'Geri yükle',
        exportDone: 'Yedek kaydedildi: {path}',
        restoreDone: 'Yedek geri yüklendi. Değişikliklerin tamamı için uygulamayı yeniden başlatın.',
        minutesUnit: 'dakika',
        hoursUnit: 'saat',
      },
      appPreferences: 'Uygulama',
      wizard: {
        driveHelp: 'Modelleri tekrar indirmemek için Google Drive’ı kullanabilirsiniz.',
        advanced: 'Gelişmiş OAuth ayarları',
        hfTitle: 'Model indirme izni',
        hfHelp: 'Model lisansını onaylayan hesabınızdan bir Read token (veya kısıtlı depo okuma izinli fine-grained token) girin. Açık modeller için atlayabilirsiniz.',
        getToken: 'Hugging Face’te anahtar oluştur',
        review: 'Özet',
        reviewTitle: 'Erişim ayarlarını gözden geçirin',
        reviewHelp: 'Model erişimi başlatma sırasında kontrol edilir.',
        reviewAction: 'Özeti gör',
        finish: 'Ayarları kaydet',
        tokenSet: 'Erişim anahtarı girildi',
        noToken: 'Anahtar girilmedi',
        edit: 'Düzenle',
        off: 'Önbellek kapalı',
        customClient: 'Özel OAuth istemcisi',
      },
      title: 'Ayarlar',
      save: 'Kaydet',
      saved: 'Kaydedildi',
      saveErrorHint: 'Değişiklikleriniz kaybolmadı. Sorunu giderip tekrar Kaydet\'e basın.',
      saving: 'Kaydediliyor...',
      idleSection: 'Boşta Kapanma Süreleri',
      minutesUnit: 'dk',
      autoWakeTitle: 'API isteğinde otomatik uyandır',
      closeToTrayTitle: 'Kapatınca sistem tepsisinde çalış',
      notificationsSectionTitle: 'Bildirimler ve GPU Yeniden Deneme',
      notificationsTitle: 'Masaüstü sistem bildirimleri',
      notificationSoundTitle: 'Bildirim sesi',
      testNotification: 'Test Et',
      retryRoundsLabel: 'GPU Tekrar Deneme Turu',
      retryCooldownLabel: 'Turlar Arası Bekleme',
      numberRange: '{min} ile {max} arasında bir tam sayı girin.',
      numberClamped: '{value} olarak düzeltildi (izin verilen: {min}–{max}).',
      numberReverted: 'Değer boş bırakılamaz; {value} korundu.',
      secondsUnit: 'sn',
      driveAccountLabel: 'Drive Hesabı',
      driveStorageLabel: 'Kullanılan Depolama',
      drivePersistentSetup: 'Google Drive Bağlantısını Kur',
      drivePersistentReady: 'Bu bilgisayarda bağlı',
      drivePersistentClear: 'Masaüstü Drive Bağlantısını Kaldır',
      driveDesktopWaiting: "Tarayıcıda Google izni bekleniyor…",
      driveDesktopCancel: "İptal et",
      driveDesktopFinishing: "Hesap doğrulanıyor…",
      driveDesktopOffline: "Bu bilgisayarda bağlı değil",
      driveConsentDenied: "Google Drive izni verilmedi. Etkin Colab hesabıyla tekrar deneyin.",
      driveOAuthClientError: "Google bu OAuth istemcisini kabul etmedi. Gelişmiş OAuth ayarlarında Drive API etkin bir masaüstü istemcisi kullanın.",
      driveApiDisabled: "Google Drive API bu istemcinin projesinde kapalı (403). API’yi etkinleştirin veya Gelişmiş OAuth ayarlarında kendi masaüstü istemcinizi seçin.",
      driveForbidden: "Google Drive erişimi reddedildi (403). Hesabınızın Drive izinlerini kontrol edin.",
      driveWrongAccount: "Google Drive için etkin Colab hesabını seçin.",
      driveVerifyFailed: "Drive hesabı doğrulanamadı. Bağlantınızı kontrol edip tekrar deneyin.",
      driveNoCallback: "Tarayıcıdan yanıt gelmedi. Yeniden bağlanın ve Google izin ekranını tamamlayın.",
      driveConsentPending: "Bir bağlantı isteği zaten açık. Tarayıcıdaki Google izin ekranını kontrol edin.",
      driveSessionExpired: "Drive oturumu geçersiz. Google Drive’a yeniden bağlanın.",
      driveCacheReadFailed: "Drive bağlı ancak önbellek okunamadı.",
      driveDesktopCacheTitle: 'Masaüstü Google Drive',
      driveDesktopCacheConnect: 'Google Drive\'ı Bağla',
      driveDesktopCacheReconnect: 'Google Drive\'ı Yeniden Bağla',
      driveDesktopCacheInspect: 'Önbelleği incele',
      driveDesktopCacheRefreshing: 'İnceleniyor...',
      driveDesktopCacheEmpty: 'Önbellek klasörü Drive\'da henüz yok.',
      driveDesktopCacheFiles: '{count} dosya',
      driveDesktopCacheFolder: 'Klasör',
      apiSection: 'Yerel API Yönlendirici',
      routerEndpointsLabel: 'Yönlendirici Adresleri',
      apiPort: 'API Portu',
      mcpPort: 'MCP Portu',
      apiKey: 'Yerel API Anahtarı',
      apiKeyPlaceholder: 'Boş bırakılırsa kimlik doğrulama kapalıdır',
      generateKey: 'Üret',
      copyKey: 'Kopyala',
      clearKey: 'Temizle',
      showKey: 'Anahtarı göster',
      hideKey: 'Anahtarı gizle',
      apiKeys: {
        title: 'API anahtarları',
        backendKeychain: 'Anahtarlar işletim sistemi anahtarlığında saklanıyor.',
        backendFile: 'Anahtarlık kullanılamıyor; anahtarlar 0600 izinli özel bir dosyada saklanıyor.',
        enableLabel: 'Servise özel anahtarları kabul et',
        enableHint: 'Her servis anahtarı yalnız kendi uç noktalarında geçerlidir; genel router anahtarı her yerde çalışmaya devam eder.',
        legacyLabel: 'Router API anahtarı (tüm servisler)',
        rotate: 'Yenile',
        revoke: 'İptal et',
        noKey: 'Anahtar yok',
        created: 'Oluşturuldu',
        lastUsed: 'Son kullanım',
        never: 'Hiç',
        newKeyWarning: 'Bu anahtarı şimdi kopyalayın; yalnızca bir kez gösterilir.',
        fingerprint: 'Parmak izi',
        serviceScoped: 'Yalnız bu servisin uç noktalarında geçerli',
      },
      externalEndpoints: {
        title: 'Harici kaynaklar',
        hint: 'Colab dışında çalışan OpenAI uyumlu vLLM veya ComfyUI sunucularını bağlayın. Chat isteklerinde model adı external:<id>/<model> olarak yazılır.',
        add: 'Kaynak ekle',
        edit: 'Düzenle',
        save: 'Kaydet',
        cancel: 'Vazgeç',
        delete: 'Sil',
        check: 'Durumu denetle',
        open: 'Tarayıcıda aç',
        enabled: 'Etkin',
        disabled: 'Kapalı',
        name: 'Ad',
        kind: 'Tür',
        baseUrl: 'Temel URL',
        modelId: 'Model kimliği',
        healthPath: 'Sağlık yolu (isteğe bağlı)',
        apiKey: 'API anahtarı (isteğe bağlı)',
        apiKeyHint: 'Anahtar işletim sistemi anahtarlığında saklanır; düzenlerken boş bırakmak mevcut anahtarı korur.',
        clearKey: 'Kayıtlı anahtarı sil',
        hasKey: 'Anahtar kayıtlı',
        noKey: 'Anahtar yok',
        statusOk: 'Erişilebilir',
        statusFailed: 'Erişilemiyor',
        empty: 'Henüz harici kaynak eklenmedi.',
        modelLabel: 'Router modeli',
        enable: 'Etkinleştir',
        disable: 'Devre dışı bırak',
      },
      hfDriveSection: 'Model erişimi',
      hfToken: 'Hugging Face erişim anahtarı',
      hfTokenPlaceholder: 'hf_...',
      useDriveCache: 'Google Drive model önbelleği',
      driveConsentHint:
        'Yeni makineler Drive için yeniden izin isteyebilir. Drive bağlı makineler izin sormaz; otomatik API/MCP başlatmaları mevcut bağlantıyı kullanır veya Drive\'ı atlar.',
      driveCachePath: 'Drive önbellek yolu',
      driveCacheLabel: 'Önbellek',
      driveClientIntro: 'Masaüstü Drive girişi için isteğe bağlı özel Google OAuth istemcisi. Boş bırakırsanız ayrı Drive izniyle varsayılan Colab OAuth istemcisi kullanılır.',
      driveClientId: 'İstemci kimliği',
      driveClientIdPlaceholder: '…apps.googleusercontent.com',
      driveClientSecret: 'İstemci gizli anahtarı',
      driveClientSecretPlaceholder: 'Yalnızca bu bilgisayarda saklanır',
      driveClientInUse: 'Masaüstü Drive girişi bu özel istemciyle yapıldı.',
      driveClientSaveFirst: 'Yeni istemciyle bağlanmak için önce ayarları kaydedin.',
      driveClientSecretMissing: 'Google OAuth istemcisinin gizli anahtarını girin.',
      driveClientReauth: 'Kayıtlı masaüstü Drive girişi farklı bir istemci kullanıyor. Bu istemciyle yeniden bağlanın.',
      driveClientReauthShared: 'Varsayılan Colab OAuth istemcisine dönmek için masaüstü Google Drive\'ı yeniden bağlayın.',
      driveStatusLabel: 'VM Drive Bağlantı Durumu',
      driveStatusText: {
        disabled: 'Devre dışı',
        configured: 'VM’de Drive bağlı değil',
        mounting: 'Bağlanıyor...',
        auth_required: 'Yetkilendirme gerekiyor',
        mounted: 'Bağlı',
        error: 'Hata',
      },
      driveConnect: 'VM\'de Drive Bağla',
      driveRetry: 'VM Drive Bağlantısını Yeniden Dene',
      driveVerify: 'VM Drive Bağlantısını Yenile',
      driveAuthPrompt: 'Tarayıcıda Colab’a Drive erişimi verin. Her yeni sanal makine için tekrar izin gerekebilir.',
      driveConfirmAuth: 'Drive Yetkisini Onayla (VM)',
      driveCopyUrl: 'URL Kopyala',
      guardrailsSection: 'CU Limitleri',
      dailyCuLimit: 'Günlük CU Limiti',
      sessionCuLimit: 'Oturum CU Limiti',
      unlimitedPlaceholder: 'Limitsiz',
      serviceLabel: 'Servis',
      modelNameLabel: 'Ad',
      modelNamePlaceholder: 'Örn: Modelim',
      hfRepoLabel: 'HF Repo ID',
      gpuLabel: 'GPU',
      addModel: 'Ekle',
      removeModel: 'Sil',
      openModelsPage: 'Modelleri Aç',
      openDriveCachePage: 'Drive Önbelleğini Aç',
      languageLabel: 'Dil',
      replayTutorial: 'Rehberi Sıfırla',
      mcpSection: 'MCP Sunucusu',
      mcpEnabledTitle: 'MCP sunucusunu etkinleştir',
      mcpApprovalTitle: 'MCP araç çağrılarında onay iste',
    },
    accounts: {
      sectionTitle: 'Google / Colab Hesapları',
      addAccount: 'Hesap Ekle',
      importCli: 'CLI Hesabını İçe Aktar',
      refreshAll: 'Tümünü Yenile',
      activeBadge: 'Aktif',
      switch: 'Geç',
      remove: 'Sil',
      empty: 'Kayıtlı hesap yok. "Hesap Ekle" veya "CLI Hesabını İçe Aktar" ile başlayın.',
      activeVmWarning:
        'Çalışan VM varken hesap değiştirilemez ve aktif hesap silinemez. Önce aktif servisleri durdurun.',
      dailySpent: 'Günlük',
      sessionSpent: 'Oturum',
      lastRefreshed: 'Yenileme',
      oauthTitle: 'Google Hesabı Bağla (OAuth2)',
      oauthInstructions:
        'Tarayıcıda Google oturumunu tamamlayın. Otomatik yönlendirme çalışmazsa yönlendirme URL\'sini veya yetki kodunu aşağıya yapıştırın.',
      oauthOpenLink: 'Yetki Bağlantısını Aç',
      oauthCopyUrl: 'URL Kopyala',
      oauthCompleteLoopback: 'Otomatik Girişi Tamamla (Loopback)',
      oauthAutoWaiting: 'Tarayıcı açıldı — Google onayı otomatik bekleniyor…',
      oauthRetryWait: 'Tekrar Otomatik Bekle',
      oauthManualLabel: 'Manuel Kod veya Yönlendirme URL\'si',
      oauthManualPlaceholder: 'http://127.0.0.1:.../callback?code=... veya yetki kodu',
      oauthManualSubmit: 'Kodu Gönder',
      reauthRequired: 'Yeniden giriş gerekli',
      reauthAction: 'Yeniden Giriş Yap',
      stopAndSwitch: 'Servisleri Durdur ve Geç',
      cancel: 'İptal',
    },
    drive: {
      authRequiredTitle: 'Google Drive yetkilendirmesi gerekli',
      authRequiredBody:
        'Yetki bağlantısını tarayıcıda açıp Drive erişimine izin verin.',
      authAutoChecking:
        'Google onayı otomatik kontrol ediliyor — izin verildiğinde kendiliğinden devam eder.',
      authManualFallback:
        'Otomatik kontrol kullanılamıyor — tarayıcıda izin verdikten sonra Onayla\'ya tıklayın.',
      openUrl: 'Bağlantıyı Aç',
      copyUrl: 'URL Kopyala',
      copiedUrl: 'Kopyalandı',
      confirmAuth: 'Drive Yetkisini Onayla',
      confirming: 'Onaylanıyor...',
      noVmHint: 'Dashboard’da çalışan bir servis yok. Bir servis başlattığınızda Drive bağlantısı denenecek.',
      saveFirstHint: 'Önce Ayarları kaydedin veya doğrudan Drive Bağla düğmesine basın.',
      errorTitle: 'Google Drive önbelleği kullanılamıyor',
      errorHint: 'Servisler önbellek olmadan da başlar; modeller yalnızca her seferinde yeniden indirilir. Düzeltmek için Ayarlar → Hugging Face ve Drive Önbelleği bölümünden Drive\'ı yeniden bağlayın.',
      settingsErrorHint: 'Servisler önbellek olmadan da başlar. Düzeltmek için aşağıdan Drive\'ı yeniden bağlayın ya da önbelleği kapatın.',
    },
    onboarding: {
      title: 'İlk kurulum',
      recheck: 'Tekrar Kontrol Et',
      cliLabel: 'Colab CLI',
      cliOk: 'Hazır',
      cliMissing: 'Bulunamadı. Kurulum komutu:',
      cliInstallCmd: 'uv tool install google-colab-cli',
      authLabel: 'Colab Hesabı',
      authOk: 'Bağlı',
      authMissing: 'Hesap bağlı değil. Ayarlardan bir Google hesabı ekleyin.',
      openAccounts: 'Hesap Ayarlarını Aç',
      driveLabel: 'Google Drive model önbelleği (Önerilen)',
      driveReady: 'Etkin',
      driveBody:
        'Model ağırlıklarını Google Drive üzerinde saklayarak sonraki Colab oturumlarında yeniden indirmeyi önler.',
      drivePathLabel: 'Drive önbellek yolu',
      enableDrive: 'Drive Önbelleğini Aç',
      enablingDrive: 'Kaydediliyor...',
      skipForNow: 'Şimdilik Atla',
      dismiss: 'Kapat',
      settingsCheckBtn: 'Kurulum Kontrolü',
      subtitle: 'İlk GPU çalıştırmanızdan önce üç kısa adım. Hepsini daha sonra Ayarlar\'dan da yapabilirsiniz.',
      progress: '{done}/{total} hazır',
      allReady: 'Her şey hazır. Aşağıdaki bir servis kartında model ve GPU seçip Başlat\'a basın ya da doğrudan Sohbet\'ten mesaj gönderin; VM otomatik uyanır.',
      checking: 'Kontrol ediliyor…',
      cliNext: 'Kurduktan sonra Tekrar Kontrol Et\'e basın.',
      copyCmd: 'Komutu kopyala',
      copied: 'Kopyalandı',
      copyFailed: 'Kopyalanamadı. Komutu seçip elle kopyalayın.',
      tourPrompt: 'CLI ve hesap hazır; ilk GPU çalıştırması için gerekenler tamam. Panelde neyin nerede olduğunu 1 dakikalık turla görün.',
      tourStart: 'Turu Başlat',
    },
    updates: {
      title: 'Uygulama Güncellemeleri',
      subtitle: 'Yeni sürümleri GitHub Releases üzerinden kontrol edin ve uygulama içinden güncelleyin.',
      currentVersion: 'Mevcut Sürüm',
      latestVersion: 'Son Sürüm',
      autoCheckLabel: 'Açılışta otomatik güncelleme kontrolü',
      autoCheckDesc: 'Açılışta arka planda GitHub Releases güncellemelerini kontrol eder.',
      checkBtn: 'Güncellemeleri Kontrol Et',
      checking: 'Kontrol ediliyor...',
      installBtn: 'Şimdi Güncelle ve Yeniden Başlat',
      installing: 'Güncelleniyor...',
      upToDate: 'Uygulama güncel.',
      noReleasesYet: 'GitHub üzerinde henüz yayınlanmış bir sürüm (release) bulunamadı.',
      availableTitle: 'Yeni güncelleme mevcut',
      releaseNotes: 'Sürüm Notları',
      viewOnGithub: "GitHub'da Gör",
      lastChecked: 'Son kontrol',
      installModeLabel: 'Kurulum Tipi',
      topbarPillTitle: 'Yeni sürüm mevcut — güncellemek için tıklayın',
      stages: {
        downloading: 'Güncelleme indiriliyor',
        verifying: 'İndirilen paket doğrulanıyor',
        installing: 'Güncelleme kuruluyor',
        restarting: 'Uygulama yeniden başlatılıyor',
        completed: 'Güncelleme indirildi',
      },
      installedRestarting: 'Güncelleme kuruldu. Uygulama yeniden başlatılıyor.',
      installedManual: 'Güncelleme paketi indirildi: {path}. Elle kurmanız gerekiyor.',
    },
    quickLaunch: {
      title: 'Tek Tıkla Başlat & Çalıştır',
      tabs: {
        flux: 'Görsel Üret',
        qwen_vl: 'Sohbet Et',
        tts_tr: 'Seslendirme',
      },
      placeholders: {
        flux: 'Bir görsel tarifi yazın (örn. sinematik İstanbul akşamı)...',
        qwen_vl: 'Bir soru yazın veya sohbet başlatın...',
        tts_tr: 'Seslendirilecek metni yazın...',
      },
      submitLabels: {
        flux: 'Üret',
        qwen_vl: 'Gönder',
        tts_tr: 'Seslendir',
      },
      fastModeLabel: 'Hızlı Mod (L4/T4)',
      fastModeHint: 'A100 kullanılamazsa otomatik olarak L4/T4 uyumlu modele geçer',
      driveReadyPill: 'Drive Hazır',
      driveConfiguredPill: 'Drive yapılandırıldı',
      driveSetupPill: 'Drive Bağla',
      driveConfiguringPill: 'Bağlanıyor...',
      fallbackActiveNotice: 'Hızlı mod aktif — asıl model: {model}',
    },
    toasts: {
      allVmsStopped: "Tüm VM'ler kapatıldı.",
      vmsStoppedCount: '{count} VM durduruldu.',
      accountSwitched: 'Aktif hesap değiştirildi.',
      accountRemoved: 'Hesap silindi.',
      accountAdded: 'Hesap eklendi: {email}',
      cliAccountImported: 'CLI hesabı içe aktarıldı: {email}',
      customModelAdded: 'Özel model eklendi.',
      customModelRemoved: 'Özel model silindi.',
      syncFailed: 'Uygulama durumu yenilenemedi.',
      syncFailedHint: 'Birkaç saniye içinde otomatik olarak yeniden denenecek.',
      dismiss: 'Bildirimi kapat',
    },
    blender: {
      experimentalBadge: 'Deneysel',
      experimentalHint: 'Canlı VM\'de henüz doğrulanmadı.',
      deviceLabel: 'Cihaz',
      versionLabel: 'Blender',
      drive: {
        mounted: 'Drive bağlı',
        notMounted: 'Drive bağlı değil',
        syncPending: 'Drive senkronu bekliyor',
        unverified: 'Drive doğrulanmadı',
      },
      dirty: {
        dirty: 'Kaydedilmemiş değişiklik',
        clean: 'Sahne kayıtlı',
        unknown: 'Sahne durumu bilinmiyor',
      },
      daemon: {
        starting: 'Blender başlıyor',
        ready: 'Blender hazır',
        restarting: 'Blender yeniden başlıyor',
        degraded: 'Blender sorunlu',
      },
      busy: 'Meşgul',
      restoredFrom: 'Otomatik kayıttan açıldı',
      rescueAvailable: 'Kurtarma dosyası kaydedildi',
      copyCommand: 'CLI Komutunu Kopyala',
      copyCommandDone: 'Kopyalandı',
      copyCommandFailed: 'Kopyalanamadı',
      skillButton: 'Skill Kur / Güncelle',
      shimButton: 'CLI Kısayolu Kur',
      shimReinstall: 'CLI Kısayolunu Yeniden Kur',
      shimUpdate: 'CLI Kısayolunu Güncelle',
      shimRepair: 'CLI Kısayolunu Onar',
      shimOutdatedHint: 'CLI kısayolu uygulamanın eski bir sürümüyle ({installed}) kurulmuş; çalışan sürüm {app}. Güncellemek için düğmeye basın.',
      shimBrokenHint: 'CLI kısayolu ({path}) artık bu uygulamayı göstermiyor. colab-blender komutunun çalışması için onarın.',
      shimConflictHint: '{path} konumunda Colab Dashboard\'un oluşturmadığı bir dosya var; üzerine yazılmaz. Dosyayı kaldırıp tekrar deneyin.',
      shimSystemHint: 'colab-blender komutu sistem paketiyle zaten kurulu; ayrıca kısayol kurmanız gerekmez.',
      shimInstalling: 'Kuruluyor...',
      shimInstalled: 'CLI kısayolu kuruldu: {command}',
      shimInstalledNotOnPath: 'CLI kısayolu kuruldu ({path}) ama PATH üzerinde değil. Klasörü PATH\'inize ekleyin.',
      shimFailed: 'CLI kısayolu kurulamadı.',
      openHint: 'Blender, sohbet/görsel/ses ekranı olmayan bir servistir. CLI veya skill ile kullanın.',
      skill: {
        title: 'Blender skill\'i',
        intro: 'Skill, AI aracınıza colab-blender komutunu nasıl kullanacağını öğretir. Kurmak istediğiniz araçları seçin.',
        loading: 'Hedefler okunuyor...',
        loadFailed: 'Skill hedefleri okunamadı.',
        close: 'Kapat',
        refresh: 'Yenile',
        install: 'Kur',
        update: 'Güncelle',
        reinstall: 'Yeniden Kur',
        overwrite: 'Üzerine Yaz',
        overwriteConfirm: 'Bu skill yerelde değiştirilmiş. Üzerine yazılırsa eski dosyanın yedeği alınır. Devam edilsin mi?',
        cancel: 'Vazgeç',
        installing: 'Kuruluyor...',
        installedOk: 'Skill kuruldu: {path}',
        backupAt: 'Yedek: {path}',
        installedVersion: 'Kurulu sürüm',
        bundledVersion: 'Uygulamadaki sürüm',
        legacyDuplicate: 'Eski konumda (~/.codex/skills) bir kopya var; elle kaldırabilirsiniz.',
        duplicateOf: '{target} ile aynı klasör; bir kez kurmak yeterli.',
        customPlaceholder: '/tam/yol/skills',
        customHint: 'Aracınızın skills klasörünün tam yolunu yazın. Skill, içindeki colab-blender/ klasörüne kurulur.',
        customInvalid: 'Bu klasör yok ya da tam (mutlak) bir yol değil. Var olan bir klasörün tam yolunu yazın.',
        targets: {
          claude: 'Claude Code',
          codex: 'Codex',
          antigravity: 'Antigravity',
          custom: 'Özel klasör',
        },
        states: {
          not_installed: 'Kurulu değil',
          up_to_date: 'Güncel',
          update_available: 'Güncelleme var',
          locally_modified: 'Yerelde değiştirilmiş',
          managed_externally: 'Dışarıdan yönetiliyor',
          tool_not_installed: 'Araç bulunamadı',
          newer_installed: 'Kurulu sürüm daha yeni',
          invalid_path: 'Geçersiz klasör',
        },
      },
    },
    errors: {
      authExpired: 'Oturum süresi doldu. Ayarlardan Google hesabınızı yeniden bağlayın.',
      activeVmsBlock: 'Aktif VM çalışırken hesap değiştirilemez veya kaldırılamaz. Önce servisleri durdurun.',
      oauthCancelled: 'Google oturum açma işlemi iptal edildi.',
      oauthTimeout: 'Tarayıcı girişi zaman aşımına uğradı. Lütfen tekrar deneyin.',
      serviceSleeping: 'Servis uyku modunda. İstek göndermeden önce başlatın.',
      timeout: 'İstek zaman aşımına uğradı. Bağlantıyı ve Colab durumunu kontrol edip tekrar deneyin.',
      connectionRefused: 'Yerel API sunucusuna bağlanılamadı. Sunucunun çalıştığından emin olun.',
      accountNotFound: 'Hesap bulunamadı. Hesap listesini yenileyip tekrar deneyin.',
      alreadyStopped: 'Makine zaten durdurulmuş.',
      stopFailed: 'Makine durdurulamadı. Ayrıntılar için Günlükler sayfasına bakın.',
      invalidPort: 'Port 1 ile 65535 arasında olmalıdır.',
      portInUse: 'Bu port başka bir uygulama tarafından kullanılıyor. Ayarlardan farklı bir port seçin.',
      workerError: 'Servis hata döndürdü. Ayrıntılar için Günlükler sayfasına bakın.',
      streamError: 'Model sunucusu hata döndürdü. Tekrar deneyin.',
      rateLimited: 'Çok fazla istek gönderildi. Biraz bekleyip tekrar deneyin.',
      httpServer: 'Servis hata döndürdü (HTTP {status}). Ayrıntılar için Günlükler sayfasına bakın.',
      stopMayRun: 'Colab VM durdurulamadı. Hâlâ çalışıyor ve CU harcıyor olabilir; Durdur\'u tekrar deneyin.',
      killAllPartial: 'Bazı VM\'ler durdurulamadı ve CU harcamaya devam ediyor olabilir. Durdur\'u tekrar deneyin.',
      duplicateGuard: 'Bu servisin mevcut oturumu durdurulamadı. Yinelenen VM oluşturmamak için işlem iptal edildi; önce durdurup tekrar deneyin.',
      updateCheckFailed: 'Güncellemeler kontrol edilemedi. Bağlantınızı kontrol edip tekrar deneyin.',
      updateDownloadFailed: 'Güncelleme indirilemedi. Bağlantınızı kontrol edip tekrar deneyin.',
      updateFileInvalid: 'İndirilen güncelleme dosyası eksik veya bozuk. Tekrar deneyin.',
      updateNoAsset: 'Bu platform için indirilebilir bir paket bulunamadı. GitHub Releases sayfasından elle güncelleyin.',
      updateUnverified: 'Bu sürümde doğrulanacak bir sağlama toplamı veya imza yok, bu yüzden kurulmadı. GitHub Releases sayfasından elle indirin.',
      updateVerificationFailed: 'İndirilen güncelleme doğrulamayı geçemedi ve kurulmadı. Daha sonra tekrar deneyin veya GitHub Releases sayfasından elle indirin.',
      bindFailed: 'Yerel API veya MCP sunucusu bu portta başlatılamadı. Ayarlardan farklı bir port deneyin (1024\'ün altındaki portlar ek yetki gerektirebilir).',
      oauthConfigMissing: 'Google ile oturum açma yapılandırılmamış: OAuth istemci ayarı bulunamadı. google-colab-cli\'yi kurun veya uygulamanın ayar klasörüne oauth_config.json ekleyin.',
      oauthFailed: 'Google ile oturum açma tamamlanamadı. Oturum açmayı yeniden başlatıp tarayıcıda erişimi onaylayın.',
      cliTokenMissing: 'Bu bilgisayarda google-colab-cli oturumu bulunamadı. Önce CLI ile oturum açın veya hesabı Google ile ekleyin.',
      modelInvalid: 'Hem model kimliğini hem Hugging Face deposunu girin.',
      modelNotFound: 'Bu özel model artık yok. Model listesini yenileyin.',
      updateInstallFailed: 'Güncelleme kurulamadı. Tekrar deneyin veya GitHub Releases sayfasından elle indirin.',
      updateSourceDirty: 'Uygulamanın bu kopyasında kaydedilmemiş yerel değişiklikler var, bu yüzden güncellenmedi. Değişiklikleri commit\'leyin veya saklayın ya da sürümü elle indirin.',
      updateUpToDate: 'Zaten en son sürümü kullanıyorsunuz.',
      blenderModelNotAllowed: 'Bu Blender sürümü desteklenmiyor. Listeden yerleşik Blender sürümlerinden birini seçin.',
      blenderGpuMismatch: 'Çalışan Blender oturumu farklı bir GPU kullanıyor. Sahneyi korumak için oturum durdurulmadı; GPU değiştirmek için önce Blender\'ı durdurun.',
      driveNotMounted: 'Google Drive bu VM\'e bağlı değil. Drive bağlamayı açıp Blender\'ı yeniden başlatın veya yerel bir yol kullanın.',
      skillInstallFailed: 'Skill dosyası kurulamadı. Klasöre yazma izniniz olduğunu kontrol edip tekrar deneyin.',
      skillManagedExternally: 'Bu skill konumu uygulama dışında yönetiliyor (ör. bir sembolik bağlantı), bu yüzden değiştirilmedi.',
      skillLocallyModified: 'Kurulu skill dosyası elle değiştirilmiş. Üzerine yazmak için onaylayın; mevcut dosyanın yedeği alınır.',
      cliShimInstallFailed: 'CLI kısayolu kurulamadı. Klasöre yazma izniniz olduğunu kontrol edip tekrar deneyin.',
      workerTokenDeliveryFailed: 'Servis erişim anahtarı Colab VM\'e iletilemedi. Servisi yeniden başlatmayı deneyin.',
      hfTokenRequired: 'Bu model için Hugging Face erişim anahtarı gerekiyor. Model sayfasında erişim koşullarını kabul edin.',
      hfTokenInvalid: 'Kayıtlı Hugging Face token geçersiz veya süresi dolmuş. Ayarlardan token\'ı güncelleyin.',
      hfTokenScopeInsufficient: 'Fine-grained Hugging Face token\'ınızın kısıtlı (gated) depoları okuma izni yok. Token ayarlarından kısıtlı depo okuma iznini açın veya bir Read token kullanıp Ayarlar\'dan güncelleyin.',
      hfAccessDenied: 'Hugging Face hesabınızın bu modele erişim izni yok. Model sayfasından lisans şartlarını onaylayın.',
      hfRepoNotFound: 'Model deposu Hugging Face\'te bulunamadı veya gizli. Depo adını ve token erişimini kontrol edin.',
      hfPreflightFailed: 'Hugging Face erişimi şu an doğrulanamadı. Bağlantınızı kontrol edip tekrar deneyin.',
      jobPathNotAllowed: 'Bu günlük yolu Ayarlar’daki iş günlüğü klasörlerinin dışında.',
      backupInvalid: 'Yedek dosyası okunamadı veya desteklenmeyen bir biçimde.',
      externalEndpointInvalid: 'Harici uç nokta ayarı geçersiz.',
      generic: 'İşlem tamamlanamadı. Ayrıntılar için Günlükler sayfasına bakın.',
    },
  },
  en: {
    locale: 'en-US',
    appName: 'Colab GPU',
    common: {
      loading: 'Loading…',
      loadingView: 'Opening {page}…',
      copied: 'Copied',
      copyFailed: 'Copy failed',
      cuPerHour: 'CU/h',
    },
    boot: {
      hint: 'Starting the background service and reading your settings.',
      slow: 'This is taking longer than usual. The background service may still be starting; give it a few more seconds.',
      failedTitle: 'Could not reach the app\'s background service',
      failedHint: 'It retries automatically every few seconds. If this does not clear up, quit Colab Dashboard from the tray menu and open it again.',
      retry: 'Retry',
      viewFailedTitle: 'This page could not be opened',
      viewFailedBody: 'Part of the app failed to load, which usually happens right after an update. Reloading the window fixes it.',
      reload: 'Reload',
      backToDashboard: 'Back to Dashboard',
    },
    nav: {
      dashboard: 'Dashboard',
      chat: 'Chat & Vision',
      flux: 'Image Studio',
      tts: 'Text to Speech',
      router: 'Router & API',
      mcp: 'MCP',
      logs: 'Logs',
      settings: 'Settings',
      machines: 'Machines & Credits',
      models: 'Models',
      driveCache: 'Drive Cache',
      jobs: 'Jobs',
      files: 'Files',
      video: 'Video',
      groupStudios: 'Studios',
      groupSystem: 'Infrastructure',
    },
    files: {
      title: 'Files',
      hint: 'Browse and transfer files between local folders, Google Drive and VM workspaces.',
      source: { local: 'Local', drive: 'Drive', vm: 'VM' },
      target: { vm: 'VM', local: 'Local', drive: 'Drive' },
      localPath: 'Local folder path',
      drivePath: 'Drive folder path',
      vmPath: 'VM folder (relative)',
      serviceLabel: 'Service',
      rootLabel: 'Root',
      rootWorkspace: 'workspace',
      rootOutputs: 'outputs',
      load: 'List',
      refresh: 'Refresh',
      empty: 'No files in this folder.',
      searchPlaceholder: 'Search files…',
      selectedCount: '{count} selected',
      transferSelected: 'Transfer selected',
      dropHint: 'Drop here to transfer',
      transferQueue: 'Transfer queue',
      queueEmpty: 'No transfers yet.',
      cancel: 'Cancel',
      destination: 'Destination',
      presetInputs: 'Inputs (inputs)',
      presetModels: 'Models (models)',
      presetOutputs: 'Outputs (outputs)',
      presetCustom: 'Custom folder',
      driveFolderLabel: 'Drive destination folder',
      serviceNotRunning: 'Service is not running',
      errorSelectTarget: 'Choose a destination first.',
      localTargetHint: 'Downloaded files are written to this local folder.',
      driveTargetHint: 'VM outputs are saved into this Drive folder.',
      transfer: 'Transfer',
      up: 'Up one folder',
      openFolder: 'Open folder',
      saveToDrive: 'Save to Drive',
      },
    connector: {
      title: 'Notebook connector',
      hint: 'Use the connector agent running inside a Colab notebook instead of the CLI (single account, beta).',
      backend: 'Colab backend',
      backendCli: 'google-colab-cli (default)',
      backendConnector: 'Notebook connector',
      runtimeUrl: 'Runtime URL',
      notebookUrl: 'Notebook URL',
      clientId: 'OAuth client id',
      accountSub: 'Linked account (sub)',
      jwksUrl: 'JWKS URL (optional)',
      saveHint: 'Save your settings before verifying the connector.',
      tokenLabel: 'Google ID token',
      tokenPlaceholder: 'Paste an ID token (stored in the secrets vault)',
      tokenSave: 'Save token',
      tokenClear: 'Clear token',
      tokenSet: 'Token stored',
      tokenMissing: 'No token',
      exportNotebook: 'Export notebook',
      exported: 'Notebook saved: {path}',
      verify: 'Verify connection',
      verifying: 'Verifying…',
      verified: 'Connection verified',
      sessions: '{count} sessions',
      loading: 'Loading connector status…',
    },
    video: {
      title: 'Video Studio',
      hint: 'Asynchronous video generation through the video worker.',
      prompt: 'Prompt',
      model: 'Model',
      duration: 'Duration (s)',
      fps: 'FPS',
      width: 'Width',
      height: 'Height',
      steps: 'Steps',
      seed: 'Seed',
      generate: 'Generate video',
      generating: 'Generating…',
      cancel: 'Cancel',
      result: 'Result',
      frames: 'Frames',
      actualDuration: 'Actual duration',
      download: 'Download',
      empty: 'No video jobs yet.',
    },
    driveCache: {
      title: 'Drive Cache',
      refresh: 'Refresh',
      refreshing: 'Refreshing...',
      loading: 'Loading cache inventory...',
      openDriveSettings: 'Open Drive Settings',
      retry: 'Retry',
      disabledTitle: 'Google Drive cache is disabled',
      disabledBody: 'Enable Google Drive cache in Settings to inspect and manage cached models.',
      setupRequiredTitle: 'Desktop Drive connection required',
      setupRequiredBody: 'Connect Google Drive in Drive settings to inspect and manage cached repositories.',
      emptyTitle: 'No cached repositories in Drive yet.',
      emptyPath: 'Folder: {path}',
      noMatchesTitle: 'No repositories match the current filters.',
      clearFilters: 'Clear Filters',
      cacheUsageLabel: 'Cache Usage',
      driveQuotaLabel: 'Google Drive Quota',
      quotaUnavailable: 'Quota unavailable',
      quotaFree: '{free} GB free',
      repoCount: '{count} repos',
      fileCount: '{count} files',
      searchPlaceholder: 'Search repo, slug, or file path',
      clearSearch: 'Clear search',
      filterAll: 'All',
      sortLabel: 'Sort by',
      sortOptions: {
        size_desc: 'Size (Largest)',
        size_asc: 'Size (Smallest)',
        name_asc: 'Name (A-Z)',
        name_desc: 'Name (Z-A)',
        status: 'Status (Issues first)',
        modified_desc: 'Recently modified',
      },
      status: {
        verified: 'Verified',
        partial: 'Partial',
        unverified: 'Unverified',
        mismatch: 'Mismatch',
      },
      statusNotes: {
        verified: 'File paths and sizes match the manifest. File contents were not checked.',
        partial: 'Contains unfinished download files.',
        unverified: 'No manifest found for size verification.',
        mismatch: 'The manifest is invalid or the files differ from its records.',
      },
      expandFiles: 'Show files',
      collapseFiles: 'Hide files',
      colPath: 'Path',
      colSize: 'Size',
      colModified: 'Modified',
      noFiles: 'No files listed.',
      trashAction: 'Move to Trash',
      inUse: 'Service active',
      notRemovable: 'Protected',
      trashModalTitle: 'Move cached repository to Trash?',
      trashModalBody: '{repo} ({size}, {files}) will be moved to Google Drive Trash.',
      trashRedownloadWarning: 'The model may need to be re-downloaded. Files in Trash still count toward your Drive quota.',
      trashCancel: 'Cancel',
      trashConfirm: 'Move to Trash',
      trashing: 'Moving...',
      trashedToast: 'Moved {repo} to Google Drive Trash.',
    },
    models: {
      title: 'Models',
      addModel: 'Add Model',
      editModel: 'Edit Model',
      closeWizard: 'Close',
      search: 'Search models or paths',
      emptyTitle: 'No matching models.',
      emptyDrive: 'No Google Drive models for this service.',
      clear: 'Clear filters',
      locked: 'Stop the service to change models.',
      allLanguages: 'All languages',
      unknownLanguage: 'Language unspecified',
      languageSpecific: 'Language-specific',
      multilingual: 'Multilingual',
      pickModel: 'Choose a model for this language',
      modelLanguage: 'Model language',
      variant: 'Separate model per language',
      filterAll: 'All',
      useModel: 'Use',
      activeBadge: 'Selected',
      editAction: 'Edit',
      removeAction: 'Remove',
      bilgeWarning: 'Before publishing a public demo or API, check attribution, trademark and naming rules. Avoid implying TÜBİTAK endorsement.',
      bilgeTerms: 'Bilge license',
      bilgeGemma: 'Gemma terms also apply.',
      sourceHf: 'Hugging Face',
      sourceDrive: 'Google Drive',
      formats: {
        transformers_safetensors: 'Transformers Safetensors',
        diffusers_safetensors: 'Diffusers Safetensors',
        vits_safetensors: 'VITS Safetensors',
        piper_onnx: 'Piper ONNX',
        unknown: 'Custom',
      },
      formatHints: {
        qwen_vl: 'config.json + .safetensors (no Python code or pickle weights)',
        flux: 'model_index.json + .safetensors (no Python code or pickle weights)',
        tts_tr: 'VITS (config.json + .safetensors) or Piper (.onnx + .onnx.json)',
      },
      wizard: {
        stepsLabel: 'Add model steps',
        stepService: 'Service & Source',
        stepSource: 'Location & Validation',
        stepDetails: 'Details',
        stepReview: 'Review',
        chooseService: 'Target Service',
        chooseSource: 'Model Source',
        hfRepoLabel: 'Hugging Face Repo ID',
        hfRepoPlaceholder: 'org/model-name',
        drivePathLabel: 'Google Drive Path',
        drivePathPlaceholder: '/content/drive/MyDrive/models/my-model',
        validate: 'Validate',
        validating: 'Validating...',
        validatedOk: 'Supported safe format verified',
        safetyBadge: 'Safe weights',
        filesMatched: '{count} files',
        gatedNotice: 'This repository requires a Hugging Face access token.',
        openHfSettings: 'Open Hugging Face settings',
        openDriveSettings: 'Open Google Drive settings',
        driveNotConnected: 'Connect Google Drive to browse and verify your Drive model files.',
        driveBrowseLabel: 'Google Drive Files',
        driveRoot: 'MyDrive',
        driveUp: 'Up',
        driveRefresh: 'Refresh',
        driveEmptyFolder: 'This folder is empty.',
        driveSelectFolder: 'Select',
        driveSelectCurrent: 'Validate this folder',
        driveSelectFile: 'Validate file',
        driveLoading: 'Reading Google Drive...',
        displayName: 'Display Name',
        displayNamePlaceholder: 'e.g. My Custom Qwen',
        recommendedGpu: 'Recommended GPU',
        estimatedVram: 'Estimated VRAM (GB)',
        noSuitableSingleGpu: 'No suitable single Colab GPU (~{vram} GB VRAM required, maximum G4 96 GB).',
        supportsVision: 'Supports vision input',
        supportsImageReference: 'Supports image reference',
        defaultVoice: 'Default Voice',
        defaultVoicePlaceholder: 'Optional (e.g. tr_TR-custom)',
        requiresHfToken: 'Requires Hugging Face token',
        reviewService: 'Service',
        reviewSource: 'Source',
        reviewLocation: 'Location',
        reviewFormat: 'Format',
        reviewHardware: 'Hardware',
        selectOnSave: 'Set as active model for this service after saving',
        back: 'Back',
        next: 'Next',
        save: 'Save Model',
        saving: 'Saving...',
        editStep: 'Edit',
        rejections: {
          unsupported_service: 'Custom models are not supported for this service.',
          invalid_hf_repo: 'Enter a valid Hugging Face repo ID (e.g. org/model-name).',
          invalid_drive_path: 'Enter a valid subfolder or file path inside /content/drive/MyDrive/.',
          drive_not_connected: 'Google Drive is not connected. Connect it in Settings → Model access first.',
          not_found: 'The specified model location was not found.',
          hf_auth_required: 'This repository is private or gated. Check your Hugging Face token.',
          arbitrary_code_blocked: 'Executable code files (.py, scripts, libraries) are blocked for custom models.',
          unsafe_weights_blocked: 'Unsafe pickle weights (.bin, .pt, .pth, .ckpt, .pkl) are not allowed. Use safetensors or ONNX.',
          unsupported_format: 'No supported safe model format was found for the selected service.',
          network_error: 'Could not validate this source. Check your connection and try again.',
        },
      },
    },
    machines: {
      title: 'Machines & Credits',
      subtitle: 'Every open Colab machine on the account — including ones opened outside this app.',
      countOne: '{count} machine',
      countMany: '{count} machines',
      accountFilter: 'Account filter',
      allAccounts: 'All accounts',
      activeAccountTag: 'active',
      readOnly: 'Read-only',
      readOnlyHint: 'This machine belongs to an account that is not currently active. Switch to that account in Settings → Accounts to stop it.',
      noMachinesInAccount: 'No machines are running on this account.',
      refresh: 'Refresh',
      lastUpdated: 'Last updated',
      empty: 'No machines are running right now.',
      listError: 'Could not list machines',
      listErrorHint: 'Check your internet connection and that a Colab account is connected in Settings → Accounts, then press Refresh.',
      loadingHint: 'Asking Colab for every open machine on this account. This usually takes a few seconds.',
      request: {
        title: 'Request a machine without a model',
        hint: 'Looks for GPU capacity without picking a model; once the machine is up, deploy a service to it from the Dashboard. An idle machine still uses CU.',
        gpu: 'GPU',
        fallbacks: 'Fallback GPUs',
        start: 'Request Machine',
        cancel: 'Cancel Request',
        dismiss: 'OK',
        searching: 'Looking for a {gpu} machine',
        ready: 'Machine ready: {gpu} ({name})',
        readyHint: 'Pick it in a service\'s "Machine" field on the Dashboard to deploy a model. If unused, it is released at {time}.',
        failed: 'Machine request failed',
        cancelled: 'Machine request cancelled.',
      },
      origin: { dashboard: 'This app', cli: 'CLI', external: 'External' },
      originHint: {
        dashboard: 'Service machine started by this app',
        cli: 'Opened on this computer with the colab CLI under another name',
        external: 'Opened by a browser notebook or another device/tool',
      },
      unnamed: 'Unnamed runtime',
      uptime: 'Uptime',
      uptimeSeen: 'at least (since first seen)',
      stop: 'Stop',
      stopping: 'Stopping…',
      confirmTitle: 'Stop this machine?',
      confirmBody: 'will be shut down; running work and unsaved data on it will be lost.',
      confirmExternal: 'This machine was opened outside this app (e.g. a notebook in the browser). That notebook’s runtime will be disconnected.',
      confirmYes: 'Yes, stop it',
      cancel: 'Cancel',
      liveLoad: 'Live load',
      estimatedRate: 'estimated',
      idleCost: 'idle',
      liveLoadHint: 'Reads GPU, VRAM, RAM, and disk usage without touching running notebooks or workloads. Paused while this page is closed.',
      loadPending: 'Sampling load…',
      loadError: 'Could not sample load',
      loadFirstHint: 'The first reading can take a few seconds.',
      loadUpdating: 'updating…',
      loadOff: 'Live load is off — use the “Live load” switch above to turn it on.',
      loadStale: 'stale',
      retry: 'Retry',
      updating: 'Updating…',
      secondsShort: 's',
      gpuUtil: 'GPU',
      vram: 'VRAM',
      cpu: 'CPU',
      ram: 'RAM',
      disk: 'Disk',
      temp: 'Temp',
      power: 'Power',
      loadAvg: 'Load avg',
      sampled: 'sampled',
      creditTitle: 'Credit (CU) consumption',
      balance: 'Balance',
      rateNow: 'Current rate',
      spentInRange: 'Spent in range',
      timeLeft: 'Runs out in',
      peakRate: 'Peak rate',
      avgRate: 'Avg spend',
      topups: 'Topped up',
      range: { '24h': '24 hours', '7d': '7 days', '30d': '30 days' },
      balanceChart: 'Balance (CU)',
      spendChart: 'Spend (CU per period)',
      noHistory: 'Not enough history yet. The CU balance is recorded regularly while the app is open; the chart fills after a few samples.',
      trackingSince: 'Tracking since',
      showTable: 'Table view',
      hideTable: 'Hide table',
      colTime: 'Period',
      colSpent: 'Spent',
      colTopup: 'Topped up',
      colPeak: 'Peak rate',
      colMachines: 'Max machines',
      perHour: '/h',
      vmCountOne: '{count} VM',
      vmCountMany: '{count} VMs',
      unitDay: 'd',
      unitHour: 'h',
      unitMinute: 'm',
      notSampled: 'Not sampled',
      externalNotebook: 'External notebook',
    },
    tray: {
      title: 'Active Machines & Resources',
      refresh: 'Refresh',
      openApp: 'Open App',
      balance: 'CU Balance',
      burnRate: 'Burn Rate',
      idle: 'Idle',
      loading: 'Loading machines…',
      emptyTitle: 'No active machines',
      emptyBody: 'Start a service or Colab session to monitor live resource usage here.',
    },
    topbar: {
      cuBalance: 'CU',
      burnRate: 'Rate',
      activeVms: 'VMs',
      activeVmsBreakdown:
        '{total} active VMs on this account: {own} started by this app, {other} from outside it',
      apiUrl: 'API',
      routerEndpoints: 'Router Endpoints',
      openaiRouter: 'OpenAI Router',
      anthropicRouter: 'Anthropic Router',
      compatRouter: 'Legacy (/v1)',
      snippetsBtn: 'Snippets',
      copied: 'Copied',
      shutdownTrigger: 'Stop VMs',
      shutdownMenuTitle: 'Running VMs',
      shutdownAllOption: 'All VMs',
      shutdownSelectedBtn: 'Stop Selected',
      shutdownConfirmTitle: 'Stop VMs',
      shutdownConfirmBody:
        'The following Google Colab sessions and SSH tunnels will be stopped:',
      shutdownConfirmBtn: 'Confirm Stop',
      trayKillAllWarning: 'Running jobs will be interrupted and unsaved work may be lost. Pending machine requests and Drive authorization will be cancelled.',
      trayKillAllBody: 'All dashboard-managed VMs will be stopped.',
      trayQuitConfirmTitle: 'Quit Colab Dashboard?',
      trayQuitConfirmBody: 'Local connections will close and ongoing requests may be interrupted.',
      trayQuitConfirmWarning: 'Quitting leaves remote VMs running. They may continue to use credits.',
      trayQuitConfirmBtn: 'Quit',
      cancel: 'Cancel',
      tutorialTooltip: 'Tour',
      refreshUsage: 'Refresh CU usage',
      mockMode: 'Browser preview (sample data)',
      tourMenuTitle: 'Tour Sections',
      tourResetAll: 'Reset All Tours',
      setupChecklist: 'Setup Checklist',
      tipsOff: 'Turn Off All Tips',
      dailyShort: 'Daily',
      sessionShort: 'Session',
      lastRefreshed: 'Refreshed',
      guardrailTriggered: 'CU Limit Reached',
      guardrailDaily: 'Daily CU limit exceeded ({spent} / {limit} CU)',
      guardrailSession: 'Session CU limit exceeded ({spent} / {limit} CU)',
      noAccount: 'No account',
      switchAccount: 'Switch account',
      switchVmWarning: 'Stop active VMs before switching accounts.',
      manageAccounts: 'Manage Accounts',
      addAccount: 'Add Account',
      refreshAccountsUsage: 'Refresh Usage',
      stopAndSwitch: 'Stop services & switch',
      reauthNeeded: 'Sign in again',
    },
    status: {
      sleeping: 'Sleeping',
      starting: 'Starting',
      running: 'Running',
      stopping: 'Stopping',
      error: 'Error',
    },
    bootStages: {
      idle: 'Idle',
      checking_access: 'Checking access',
      provisioning_vm: 'Provisioning VM',
      mounting_drive: 'Mounting Drive',
      uploading_worker: 'Uploading worker',
      installing_deps: 'Installing packages',
      downloading_model: 'Downloading model',
      loading_model: 'Loading model to GPU',
      opening_tunnel: 'Opening SSH tunnel',
      health_check: 'Health check',
      ready: 'Ready',
      error: 'Error',
    },
    wake: {
      sleepingAuto: 'Service is sleeping. Sending a request boots the VM.',
      sleepingManual: 'Service is sleeping and auto-wake is off.',
    },
    services: {
      errorHint: 'Full details are in Logs. Press Start to try again, or pick another GPU above.',
      errorHintRunning: 'The VM may still be running and using CU. Stop it with Stop VMs in the top bar or from Machines & Credits; details are in Logs.',
      openHfSettings: 'Open Hugging Face settings',
      openHfModelPage: 'Open model page on Hugging Face',
      openAccountSettings: 'Open account settings',
      qwen_vl: { title: 'Chat & Vision' },
      flux: { title: 'Image Studio' },
      tts_tr: { title: 'Text to Speech' },
      blender: { title: 'Blender 3D' },
      model: 'Model',
      gpu: 'GPU',
      highRam: 'High-RAM',
      gpuBusy: 'busy',
      retryGpus: 'Fallback GPUs',
      retryNone: 'None',
      retryGpusHint: 'If the GPU you picked has no capacity, only the ones ticked here are tried instead.',
      retryAskRemember: 'Use for future starts too',
      retryOnceActive: 'Also trying, for this start only: {gpus}',
      where: 'Where to run',
      whereMachines: 'Running machines (starts right away)',
      whereNew: 'Request a new machine',
      newMachineSettings: 'New machine options',
      highRamUnsupported: 'not available on {gpu}',
      retryAskTitle: '{gpu} has no capacity right now; still waiting for it.',
      retryAskHint: 'You can allow another GPU as well (its CU cost may differ):',
      retryAskAdd: 'Also try {gpu} ({vram} GB)',
      machineFreeVram: '{free} GB free',
      machineHint: 'The model is deployed to this machine, which is already up, so there is no wait for a new one. Stopping the service also stops the machine.',
      machineHintExternal: 'This machine was opened outside the app. A notebook running on it shares the VRAM; stopping the service also stops the machine.',
      startOnMachine: 'Start on This Machine',
      idleRemaining: 'Stops in',
      idleSleeping: 'Idle timeout',
      start: 'Start',
      stop: 'Stop',
      starting: 'Starting',
      stopping: 'Stopping',
      openPlayground: 'Open',
      hfTokenTag: 'HF Token',
      driveSourceTag: 'Drive',
      uncensoredTag: 'Uncensored',
      standardTag: 'Official',
      driveStatus: {
        disabled: 'Drive: Disabled',
        configured: 'Drive: Not mounted',
        mounting: 'Drive: Mounting',
        auth_required: 'Drive: Auth Needed',
        mounted: 'Drive: Mounted',
        error: 'Drive: Error',
        off: 'Drive: Off',
      },
      resources: {
        panelTitle: 'Active VM Resources',
        collecting: 'Collecting telemetry...',
        gpu: 'GPU',
        vram: 'VRAM',
        ram: 'RAM',
        disk: 'Disk',
        cpu: 'CPU',
        coresUnit: 'cores',
      },
    },
    dashboard: {
      title: 'Services',
      apiSnippets: 'API & CLI Snippets',
      logsTitle: 'Live Console',
      logsAll: 'All',
      logsClear: 'Clear',
      logsEmpty: 'No logs yet.',
      logsAutoScroll: 'Auto-scroll',
      logsExpand: 'Expand',
      logsCollapse: 'Collapse',
    },
    snippets: {
      title: 'API & CLI Snippets',
      copy: 'Copy',
      copied: 'Copied',
      chatTab: 'Chat',
      fluxTab: 'Image',
      ttsTab: 'Text to Speech',
      codexTab: 'Codex',
      claudeTab: 'Claude Code',
      codexEnvLabel: 'Environment (Bash)',
      codexConfigLabel: '~/.codex/config.toml',
      claudeCliLabel: 'Claude Code CLI',
      claudeSdkLabel: 'Python (anthropic SDK)',
    },
    logsPage: {
      title: 'Logs and Diagnostics',
      serviceFilter: 'Service',
      levelFilter: 'Level',
      searchPlaceholder: 'Search logs...',
      allServices: 'All Services',
      allLevels: 'All Levels',
      systemService: 'System',
      pauseScroll: 'Pause Scroll',
      resumeScroll: 'Resume Scroll',
      clear: 'Clear',
      empty: 'No matching log entries.',
      emptyNoLogsTitle: 'Nothing logged yet',
      emptyNoLogs: 'Service start-ups, requests, GPU fallbacks and errors appear here as they happen. Start a service or send a request to see activity.',
      resetFilters: 'Clear filters',
      exportTitle: 'Export for GitHub Issues / PRs',
      formatLabel: 'Format',
      formatLog: 'Plain Log (.log)',
      formatJson: 'Structured JSON (.json)',
      formatMarkdown: 'GitHub Issue (.md)',
      saveFile: 'Save to File',
      copyClipboard: 'Copy to Clipboard',
      savedTo: 'Saved to:',
      copiedClipboard: 'Copied to clipboard',
      redactedCount: 'secrets/paths redacted',
      loadOlder: 'Load older logs ({count})',
    },
    tour: {
      back: 'Back',
      next: 'Next',
      gotIt: 'Got it',
      skip: 'Skip',
      skipAll: 'Skip all tips',
      close: 'Close tour',
      skippedToast: 'Tour skipped. Replay it anytime from the ? menu at the top right.',
      skippedAllToast: 'Tips are off for every page. Replay any tour from the ? menu or Settings.',
      progress: '{done} of {total} page tours seen',
      sections: {
        dashboard: 'Dashboard',
        chat: 'Chat & Vision',
        flux: 'Image Studio',
        tts: 'Text to Speech',
        mcp: 'MCP',
        logs: 'Logs',
        settings: 'Settings',
      },
    },
    chat: {
      title: 'Chat & Vision',
      messageLabel: 'Message',
      newChat: 'New Chat',
      untitledChat: 'New Chat',
      threadsToggle: 'Threads',
      rename: 'Rename',
      deleteChat: 'Delete',
      clear: 'Clear',
      stopStream: 'Stop',
      placeholder: 'Type a message or drop an image (Enter to send, Shift+Enter for newline)',
      send: 'Send',
      attachImage: 'Attach Image',
      dropHint: 'Drop image here',
      emptyState: 'Send a prompt or attach an image for analysis.',
      emptyTitle: 'Start a conversation',
      emptyWakeHint: 'Your first message wakes the Colab VM; loading the model can take a few minutes and uses CU. Replies are fast after that until the idle timeout.',
      streaming: 'Receiving response...',
      systemPrompt: 'System prompt (optional)',
      systemPromptToggle: 'System',
      temperature: 'Temperature',
      maxTokens: 'Max Tokens',
      thinkingLabel: 'Thinking Process',
      stopped: 'Response stopped.',
      imageAttached: 'Image',
      loadOlder: 'Load older messages ({count})',
    },
    router: {
      title: 'API Router (OpenAI & Anthropic)',
      authSection: 'Port & API Key',
    },
    mcp: {
      title: 'MCP Audit and Connection',
      enabledLabel: 'MCP Server',
      portLabel: 'MCP Port',
      applyPort: 'Apply',
      approvalModeLabel: 'Execution Mode',
      modeDirect: 'Auto-Run',
      modeApproval: 'Require Approval',
      httpEndpoint: 'HTTP /mcp',
      stdioCommand: 'Stdio Command',
      copySnippet: 'Copy mcp_config.json',
      snippetCopied: 'Copied',
      showSnippet: 'Show Config',
      hideSnippet: 'Hide Config',
      pendingTitle: 'Pending Approvals',
      approve: 'Approve',
      reject: 'Reject',
      auditTitle: 'MCP Tool Calls',
      allTools: 'All Tools',
      allStatuses: 'All Statuses',
      clearAudit: 'Clear',
      emptyAudit: 'No MCP tool calls recorded yet.',
      emptyAuditTitle: 'No agent connected yet',
      emptyAuditHint: 'Add the HTTP /mcp URL or the mcp_config.json snippet above to Claude Code, Codex or any MCP client. Every tool call the agent makes shows up here live.',
      emptyAuditDisabled: 'The MCP server is off. Turn it on above so agents can use your GPU services.',
      emptyFiltered: 'No calls match these filters.',
      resetFilters: 'Clear filters',
      argumentsLabel: 'Arguments',
      resultLabel: 'Result',
      replayLabel: 'Replay Recipe',
      rejectedByUser: 'Rejected by you.',
      approvalTimedOut: 'Approval timed out; the call was not run.',
      status: {
        pending_approval: 'Pending Approval',
        running: 'Running',
        completed: 'Completed',
        rejected: 'Rejected',
        error: 'Error',
      },
    },
    flux: {
      title: 'Image Studio',
      promptLabel: 'Prompt',
      promptPlaceholder: 'e.g. Cinematic cyberpunk Istanbul skyline at dusk, neon reflections',
      negativeLabel: 'Negative Prompt (Optional)',
      negativePlaceholder: 'e.g. blurry, low quality, watermark',
      sizeLabel: 'Resolution',
      stepsLabel: 'Steps',
      seedLabel: 'Seed',
      seedPlaceholder: 'Random',
      loraLabel: 'LoRA Repo (Optional)',
      loraPlaceholder: 'user/model-lora',
      generate: 'Generate',
      generating: 'Generating...',
      downloadPng: 'Download PNG',
      emptyGallery: 'Generated images appear here.',
      emptyGalleryTitle: 'No images yet',
      emptyGalleryHint: 'Write a prompt in the panel on the left and press Generate. The first image wakes a GPU and loads the model, so it takes longer than the ones after it.',
      modelLabel: 'Model',
      historyTitle: 'Generation History',
      clearHistory: 'Clear',
      reusePrompt: 'Reuse',
      deleteImage: 'Delete',
      refImagesLabel: 'Reference Images',
      removeRef: 'Remove {name}',
      refDropHint: 'Drop images here or browse',
      refBrowse: 'Browse',
      refLimitError: 'Maximum {max} reference images allowed.',
      refSizeError: 'Each file must be under {mb} MB.',
      refTypeError: 'Only PNG, JPG, or WebP images are supported.',
      invalidImageResponse: 'The server returned an invalid image response. Try again.',
      fileReadError: 'Could not read {name}.',
    },
    tts: {
      title: 'Text to Speech',
      modelLabel: 'Model',
      languageLabel: 'Language',
      voiceLabel: 'Voice',
      formatLabel: 'Format',
      textLabel: 'Text',
      textPlaceholder: 'Enter text to synthesize...',
      presetsLabel: 'Sample Presets',
      cloneLabel: 'Reference Audio (Clone)',
      cloneHint: 'Upload 6-15s WAV/MP3',
      cloneUploaded: 'Uploaded',
      cloneClear: 'Remove',
      cloneSupported: 'Supported',
      refTextLabel: 'Reference Transcript (Optional)',
      refTextPlaceholder: 'Transcript of the reference audio clip...',
      refAudioRequired: 'This model requires a reference audio clip to synthesize speech.',
      unsupportedLanguage: 'The selected language is not supported by this model.',
      synthesize: 'Synthesize',
      synthesizing: 'Synthesizing...',
      downloadAudio: 'Download',
      playAudio: 'Play',
      stopAudio: 'Stop',
      nativePlaybackNotice: 'Built-in audio player requires gst-plugins-good; clips play via the system player ({player}).',
      noPlaybackNotice: 'Built-in audio player requires gst-plugins-good and no system audio player was found; download clips to listen.',
      historyTitle: 'Generated Clips',
      emptyHistory: 'Synthesized audio clips appear here.',
      emptyHistoryTitle: 'No clips yet',
      emptyHistoryHint: 'Type text, pick a model, language, and voice, then press Synthesize. The first request wakes a GPU and can take a few minutes.',
      presets: [
        'Hello! Today we are testing multilingual neural speech synthesis running on a Colab GPU.',
        'The quick brown fox jumps over the lazy dog near the quiet harbor at dusk.',
        'Switch models, voices, and languages from a single OpenAI-compatible local endpoint.',
      ],
    },
    jobs: {
      title: 'Jobs',
      tabs: { logs: 'Logs', sessions: 'Sessions', history: 'History' },
      refresh: 'Refresh',
      emptyTitle: 'No job logs found',
      emptyBody: 'Files ending in .log, .out or .err written to the folders in Settings appear here.',
      noSessions: 'No session history yet',
      state: {
        failed: 'Failed',
        stalled: 'Stalled',
        running: 'Running',
        finished: 'Finished',
        quiet: 'No new output',
      },
      progress: 'Progress',
      eta: 'Left',
      speed: 'Speed',
      silent: 'Silent',
      session: 'Machine',
      metrics: 'Metrics',
      lastError: 'Last error',
      jumpToError: 'Jump to last error',
      selectJob: 'Select a job',
      noLogSelected: 'Select a job to read its log.',
      noMetrics: 'No chartable metrics for this job yet.',
      searchJobs: 'Search jobs...',
      logTitle: 'Log',
      runsSummary: 'Runs',
      machineHours: 'Machine hours (7 days)',
      spendToday: 'Today',
      spend30d: '30 days',
      sessionsTitle: 'Session history',
      sessionsEmpty: 'No session history yet.',
      eventsEmpty: 'No events recorded for this session.',
      eventCode: 'Code',
      eventOutput: 'Output',
      eventError: 'Error',
      eventImages: 'images',
      ledgerEmpty: 'No recorded jobs yet.',
      ledgerFilterAll: 'All',
      ledgerFilterFailed: 'Failed',
      ledgerRetry: 'Retry',
      ledgerRetrying: 'Retrying...',
      ledgerEvents: 'Stages',
      ledgerStatus: {
        queued: 'Queued',
        running: 'Running',
        succeeded: 'Succeeded',
        failed: 'Failed',
        cancelled: 'Cancelled',
        interrupted: 'Interrupted',
        needs_attention: 'Needs attention',
      },
      ledgerKind: { service_start: 'Service start', service_stop: 'Service stop', image: 'Image' },
    },
    attention: {
      title: 'Needs attention',
      allClear: 'Nothing needs attention.',
      critical: 'Critical',
      warning: 'Warning',
      copyCommand: 'Copy command',
      kinds: {
        orphan: 'No CLI session',
        runway: 'Compute units low',
        idle: 'Idle',
        stalled: 'Stalled job',
        failed: 'Failed run',
      },
    },
    palette: {
      placeholder: 'Search pages, machines or jobs...',
      pages: 'Pages',
      noResults: 'No results',
      hint: 'Press Ctrl/⌘ K to open, Esc to close',
    },
    settings: {
      sections: {
        general: 'General',
        access: 'Model access',
        accounts: 'Accounts',
        models: 'Models',
        api: 'API & MCP',
        updates: 'Updates',
        alerts: 'Alerts',
      },
      alerts: {
        title: 'Alerts and backup',
        idleLabel: 'Idle alert threshold',
        stallLabel: 'Stalled job threshold',
        runwayLabel: 'Compute units alert threshold',
        logDirsLabel: 'Job log folders',
        logDirsHint: 'Point colab run output at these folders (one folder per line).',
        addDir: 'Add folder',
        removeDir: 'Remove',
        backupTitle: 'Backup',
        backupBody: 'Settings, credit history and chats are saved to one file. API keys and account sessions are never included.',
        exportBackup: 'Create backup',
        importPathLabel: 'Backup file',
        importPathHint: 'Path of the .json file to restore',
        importBackup: 'Restore',
        exportDone: 'Backup saved: {path}',
        restoreDone: 'Backup restored. Restart the app for every change to apply.',
        minutesUnit: 'minutes',
        hoursUnit: 'hours',
      },
      appPreferences: 'Application',
      wizard: {
        driveHelp: 'Use Google Drive to reuse downloaded models.',
        advanced: 'Advanced OAuth settings',
        hfTitle: 'Model download access',
        hfHelp: 'Enter a Read token (or a fine-grained token with public gated repo read access) from an account that accepted the model license. Skip for public models.',
        getToken: 'Create a token on Hugging Face',
        review: 'Review',
        reviewTitle: 'Review your access settings',
        reviewHelp: 'Model access is checked at startup.',
        reviewAction: 'Review settings',
        finish: 'Save settings',
        tokenSet: 'Token entered',
        noToken: 'No token entered',
        edit: 'Edit',
        off: 'Cache disabled',
        customClient: 'Custom OAuth client',
      },
      title: 'Settings',
      save: 'Save',
      saved: 'Saved',
      saveErrorHint: 'Your changes are still here. Fix the problem and press Save again.',
      saving: 'Saving...',
      idleSection: 'Idle Timeouts',
      minutesUnit: 'min',
      autoWakeTitle: 'Auto-wake on API request',
      closeToTrayTitle: 'Keep running in system tray',
      notificationsSectionTitle: 'Notifications & GPU Retry',
      notificationsTitle: 'Desktop system notifications',
      notificationSoundTitle: 'Notification sound',
      testNotification: 'Test',
      retryRoundsLabel: 'GPU Retry Rounds',
      retryCooldownLabel: 'Wait Between Rounds',
      numberRange: 'Enter a whole number between {min} and {max}.',
      numberClamped: 'Adjusted to {value} (allowed: {min}–{max}).',
      numberReverted: 'A value is required; kept {value}.',
      secondsUnit: 'sec',
      driveAccountLabel: 'Drive Account',
      driveStorageLabel: 'Storage Used',
      drivePersistentSetup: 'Set up Google Drive access',
      drivePersistentReady: 'Connected on this computer',
      drivePersistentClear: 'Disconnect desktop Drive',
      driveDesktopWaiting: "Waiting for Google approval in your browser…",
      driveDesktopCancel: "Cancel",
      driveDesktopFinishing: "Verifying account…",
      driveDesktopOffline: "Not connected on this computer",
      driveConsentDenied: "Google Drive permission was not granted. Retry with the active Colab account.",
      driveOAuthClientError: "Google rejected the OAuth client. Use a desktop client with the Drive API enabled in Advanced OAuth settings.",
      driveApiDisabled: "Google Drive API is disabled for this project (403). Enable it or use your own desktop client in Advanced OAuth settings.",
      driveForbidden: "Google Drive access denied (403). Check the Drive permissions for your account.",
      driveWrongAccount: "Sign in to Drive with the active Colab account.",
      driveVerifyFailed: "Could not verify the Drive account. Check your connection and retry.",
      driveNoCallback: "No browser response arrived. Reconnect and complete the Google consent screen.",
      driveConsentPending: "A connection request is already open. Check the Google consent screen in your browser.",
      driveSessionExpired: "Drive sign-in expired. Reconnect Google Drive.",
      driveCacheReadFailed: "Drive is connected, but the cache could not be read.",
      driveDesktopCacheTitle: 'Desktop Google Drive',
      driveDesktopCacheConnect: 'Connect Google Drive',
      driveDesktopCacheReconnect: 'Reconnect Google Drive',
      driveDesktopCacheInspect: 'Inspect cache',
      driveDesktopCacheRefreshing: 'Inspecting...',
      driveDesktopCacheEmpty: 'Cache folder does not exist on Drive yet.',
      driveDesktopCacheFiles: '{count} files',
      driveDesktopCacheFolder: 'Folder',
      apiSection: 'Local API Router',
      routerEndpointsLabel: 'Router URLs',
      apiPort: 'API Port',
      mcpPort: 'MCP Port',
      apiKey: 'Local API Key',
      apiKeyPlaceholder: 'Leave empty to allow open access on localhost',
      generateKey: 'Generate',
      copyKey: 'Copy',
      clearKey: 'Clear',
      showKey: 'Show key',
      hideKey: 'Hide key',
      apiKeys: {
        title: 'API keys',
        backendKeychain: 'Keys are stored in the OS keychain.',
        backendFile: 'Keychain unavailable; keys are stored in a private 0600 file.',
        enableLabel: 'Accept per-service API keys',
        enableHint: 'Each service key works only on its own routes; the global router key keeps working everywhere.',
        legacyLabel: 'Router API key (all services)',
        rotate: 'Rotate',
        revoke: 'Revoke',
        noKey: 'No key',
        created: 'Created',
        lastUsed: 'Last used',
        never: 'Never',
        newKeyWarning: 'Copy this key now; it is shown only once.',
        fingerprint: 'Fingerprint',
        serviceScoped: 'Valid only on the routes of this service',
      },
      externalEndpoints: {
        title: 'External sources',
        hint: 'Connect OpenAI-compatible vLLM or ComfyUI servers outside Colab. Chat requests address them as external:<id>/<model>.',
        add: 'Add source',
        edit: 'Edit',
        save: 'Save',
        cancel: 'Cancel',
        delete: 'Delete',
        check: 'Check status',
        open: 'Open in browser',
        enabled: 'Enabled',
        disabled: 'Disabled',
        name: 'Name',
        kind: 'Kind',
        baseUrl: 'Base URL',
        modelId: 'Model ID',
        healthPath: 'Health path (optional)',
        apiKey: 'API key (optional)',
        apiKeyHint: 'Stored in the OS keychain; leaving it blank while editing keeps the existing key.',
        clearKey: 'Remove stored key',
        hasKey: 'Key stored',
        noKey: 'No key',
        statusOk: 'Reachable',
        statusFailed: 'Unreachable',
        empty: 'No external sources yet.',
        modelLabel: 'Router model',
        enable: 'Enable',
        disable: 'Disable',
      },
      hfDriveSection: 'Model access',
      hfToken: 'Hugging Face Token',
      hfTokenPlaceholder: 'hf_...',
      useDriveCache: 'Google Drive model cache',
      driveConsentHint:
        'New runtimes may request fresh Drive consent. Already-mounted runtimes skip the prompt; unattended API/MCP starts reuse an existing mount or skip Drive.',
      driveCachePath: 'Drive cache path',
      driveCacheLabel: 'Cache',
      driveClientIntro: 'Optional custom Google OAuth desktop client for Drive access. Leave blank to use the default Colab OAuth client with separate Drive consent.',
      driveClientId: 'Client ID',
      driveClientIdPlaceholder: '…apps.googleusercontent.com',
      driveClientSecret: 'Client secret',
      driveClientSecretPlaceholder: 'Stored on this computer only',
      driveClientInUse: 'Desktop Drive access was authorized with this custom client.',
      driveClientSaveFirst: 'Save settings first to connect with the new client.',
      driveClientSecretMissing: 'Enter the Google OAuth client secret.',
      driveClientReauth: 'The saved desktop Drive login uses another client. Reconnect desktop Google Drive to use this one.',
      driveClientReauthShared: 'Reconnect desktop Google Drive to switch back to the default Colab OAuth client.',
      driveStatusLabel: 'VM Drive Mount Status',
      driveStatusText: {
        disabled: 'Disabled',
        configured: 'Drive not mounted on VM',
        mounting: 'Mounting...',
        auth_required: 'Authorization required',
        mounted: 'Mounted',
        error: 'Error',
      },
      driveConnect: 'Connect Drive on VM',
      driveRetry: 'Retry Drive on VM',
      driveVerify: 'Reconnect Drive on VM',
      driveAuthPrompt: 'Allow Colab to access Drive in your browser. Each new runtime may need fresh approval.',
      driveConfirmAuth: 'Confirm Drive Authorized (VM)',
      driveCopyUrl: 'Copy URL',
      guardrailsSection: 'CU Limits',
      dailyCuLimit: 'Daily CU Limit',
      sessionCuLimit: 'Session CU Limit',
      unlimitedPlaceholder: 'Unlimited',
      serviceLabel: 'Service',
      modelNameLabel: 'Name',
      modelNamePlaceholder: 'e.g. My Model',
      hfRepoLabel: 'HF Repo ID',
      gpuLabel: 'GPU',
      addModel: 'Add',
      removeModel: 'Remove',
      openModelsPage: 'Open Models',
      openDriveCachePage: 'Open Drive Cache',
      languageLabel: 'Language',
      replayTutorial: 'Reset All Tours',
      mcpSection: 'MCP Server',
      mcpEnabledTitle: 'Enable MCP server',
      mcpApprovalTitle: 'Require approval for MCP tool calls',
    },
    accounts: {
      sectionTitle: 'Google / Colab Accounts',
      addAccount: 'Add Account',
      importCli: 'Import CLI Account',
      refreshAll: 'Refresh All CU',
      activeBadge: 'Active',
      switch: 'Switch',
      remove: 'Remove',
      empty: 'No accounts linked yet. Add a Google account or import from Colab CLI.',
      activeVmWarning:
        'Active VMs are running. Stop active services before switching accounts or removing the active account.',
      dailySpent: 'Daily',
      sessionSpent: 'Session',
      lastRefreshed: 'Refreshed',
      oauthTitle: 'Connect Google Account (OAuth2)',
      oauthInstructions:
        'Complete sign-in in your browser. Use automatic loopback completion or paste the redirect URL / authorization code below.',
      oauthOpenLink: 'Open Auth Link',
      oauthCopyUrl: 'Copy URL',
      oauthCompleteLoopback: 'Complete Automatic Sign-In (Loopback)',
      oauthAutoWaiting: 'Browser opened — waiting automatically for Google sign-in…',
      oauthRetryWait: 'Retry Auto-Sign-In',
      oauthManualLabel: 'Manual Code or Redirect URL',
      oauthManualPlaceholder: 'http://127.0.0.1:.../callback?code=... or auth code',
      oauthManualSubmit: 'Submit Code',
      reauthRequired: 'Re-auth required',
      reauthAction: 'Re-authenticate',
      stopAndSwitch: 'Stop services & switch',
      cancel: 'Cancel',
    },
    drive: {
      authRequiredTitle: 'Google Drive authorization required',
      authRequiredBody:
        'Open the Google authorization link below and allow Drive access.',
      authAutoChecking:
        'Checking automatically for Google approval — resumes as soon as granted.',
      authManualFallback:
        'Automatic check unavailable — after granting access in your browser, click Confirm.',
      openUrl: 'Open URL',
      copyUrl: 'Copy URL',
      copiedUrl: 'Copied',
      confirmAuth: 'Confirm Drive Authorized',
      confirming: 'Confirming...',
      noVmHint: 'No dashboard service is running. Drive will connect on the next manual start.',
      saveFirstHint: 'Save settings or click Connect Drive to turn on the Drive cache.',
      errorTitle: 'Google Drive cache unavailable',
      errorHint: 'Services still start without the cache; models just download fresh each time. To fix it, reconnect Drive in Settings → Hugging Face and Drive Cache.',
      settingsErrorHint: 'Services still start without the cache. To fix it, reconnect Drive below or turn the cache off.',
    },
    onboarding: {
      title: 'Initial setup',
      recheck: 'Re-check',
      cliLabel: 'Colab CLI',
      cliOk: 'Ready',
      cliMissing: 'Not found. Install with:',
      cliInstallCmd: 'uv tool install google-colab-cli',
      authLabel: 'Colab Account',
      authOk: 'Connected',
      authMissing: 'No account linked. Add a Google account in Settings.',
      openAccounts: 'Open Account Settings',
      driveLabel: 'Google Drive model cache (Recommended)',
      driveReady: 'Enabled',
      driveBody:
        'Stores model weights on Google Drive to skip full re-downloads across Colab sessions.',
      drivePathLabel: 'Drive cache path',
      enableDrive: 'Enable Drive Cache',
      enablingDrive: 'Saving...',
      skipForNow: 'Skip for now',
      dismiss: 'Dismiss',
      settingsCheckBtn: 'Setup Check',
      subtitle: 'Three short steps before your first GPU run. You can also do all of them later from Settings.',
      progress: '{done}/{total} ready',
      allReady: 'All set. Pick a model and GPU on a service card below and press Start, or just send a message from Chat: the VM wakes automatically.',
      checking: 'Checking…',
      cliNext: 'After installing, press Re-check.',
      copyCmd: 'Copy command',
      copied: 'Copied',
      copyFailed: 'Could not copy. Select the command and copy it manually.',
      tourPrompt: 'CLI and account are ready, so you can run your first GPU job. Take a 1-minute tour to see where everything is on the dashboard.',
      tourStart: 'Start tour',
    },
    updates: {
      title: 'App Updates',
      subtitle: 'Check GitHub Releases for new versions and install updates in-app.',
      currentVersion: 'Current Version',
      latestVersion: 'Latest Version',
      autoCheckLabel: 'Check for updates automatically on startup',
      autoCheckDesc: 'Checks GitHub Releases in the background at startup.',
      checkBtn: 'Check for Updates',
      checking: 'Checking...',
      installBtn: 'Update & Restart Now',
      installing: 'Updating...',
      upToDate: 'You are on the latest version.',
      noReleasesYet: 'No published GitHub Releases found yet.',
      availableTitle: 'New update available',
      releaseNotes: 'Release Notes',
      viewOnGithub: 'View on GitHub',
      lastChecked: 'Last checked',
      installModeLabel: 'Install Mode',
      topbarPillTitle: 'New update available — click to update',
      stages: {
        downloading: 'Downloading update',
        verifying: 'Verifying downloaded package',
        installing: 'Installing update',
        restarting: 'Restarting the app',
        completed: 'Update downloaded',
      },
      installedRestarting: 'Update installed. Restarting the app.',
      installedManual: 'Update package downloaded to {path}. Install it manually.',
    },
    quickLaunch: {
      title: '1-Click Launch & Run',
      tabs: {
        flux: 'Image Gen',
        qwen_vl: 'Chat',
        tts_tr: 'Text to Speech',
      },
      placeholders: {
        flux: 'Describe an image to generate...',
        qwen_vl: 'Ask a question or start chatting...',
        tts_tr: 'Enter text to synthesize...',
      },
      submitLabels: {
        flux: 'Generate',
        qwen_vl: 'Send',
        tts_tr: 'Speak',
      },
      fastModeLabel: 'Fast Mode (L4/T4)',
      fastModeHint: 'Switches to an L4/T4-ready model when A100 is unavailable',
      driveReadyPill: 'Drive Ready',
      driveConfiguredPill: 'Drive configured',
      driveSetupPill: 'Connect Drive',
      driveConfiguringPill: 'Connecting...',
      fallbackActiveNotice: 'Fast fallback active (primary: {model})',
    },
    toasts: {
      allVmsStopped: 'All VMs stopped.',
      vmsStoppedCount: 'Stopped {count} VM(s).',
      accountSwitched: 'Switched active account.',
      accountRemoved: 'Account removed.',
      accountAdded: 'Account added: {email}',
      cliAccountImported: 'Imported CLI account: {email}',
      customModelAdded: 'Custom model added.',
      customModelRemoved: 'Custom model removed.',
      syncFailed: 'Could not refresh app state.',
      syncFailedHint: 'It retries automatically in a few seconds.',
      dismiss: 'Dismiss notification',
    },
    blender: {
      experimentalBadge: 'Experimental',
      experimentalHint: 'Not yet verified on a live VM.',
      deviceLabel: 'Device',
      versionLabel: 'Blender',
      drive: {
        mounted: 'Drive mounted',
        notMounted: 'Drive not mounted',
        syncPending: 'Drive sync pending',
        unverified: 'Drive unverified',
      },
      dirty: {
        dirty: 'Unsaved changes',
        clean: 'Scene saved',
        unknown: 'Scene state unknown',
      },
      daemon: {
        starting: 'Blender starting',
        ready: 'Blender ready',
        restarting: 'Blender restarting',
        degraded: 'Blender degraded',
      },
      busy: 'Busy',
      restoredFrom: 'Restored from autosave',
      rescueAvailable: 'Rescue file saved',
      copyCommand: 'Copy CLI Command',
      copyCommandDone: 'Copied',
      copyCommandFailed: 'Copy failed',
      skillButton: 'Install / Update Skill',
      shimButton: 'Install CLI Shortcut',
      shimReinstall: 'Reinstall CLI Shortcut',
      shimUpdate: 'Update CLI Shortcut',
      shimRepair: 'Repair CLI Shortcut',
      shimOutdatedHint: 'The CLI shortcut was installed by an older version of the app ({installed}); the running version is {app}. Update it to match.',
      shimBrokenHint: 'The CLI shortcut ({path}) no longer points at this app. Repair it so colab-blender keeps working.',
      shimConflictHint: 'A file that Colab Dashboard did not create is at {path}; it is never overwritten. Remove it and try again.',
      shimSystemHint: 'The colab-blender command is already provided by the system package; a separate shortcut is not needed.',
      shimInstalling: 'Installing...',
      shimInstalled: 'CLI shortcut installed: {command}',
      shimInstalledNotOnPath: 'CLI shortcut installed ({path}) but it is not on your PATH. Add its folder to PATH.',
      shimFailed: 'The CLI shortcut could not be installed.',
      openHint: 'Blender has no chat, image or speech screen. Use it through the CLI or the skill.',
      skill: {
        title: 'Blender skill',
        intro: 'The skill teaches your AI tool how to use the colab-blender command. Pick the tools to install it for.',
        loading: 'Reading targets...',
        loadFailed: 'Could not read the skill targets.',
        close: 'Close',
        refresh: 'Refresh',
        install: 'Install',
        update: 'Update',
        reinstall: 'Reinstall',
        overwrite: 'Overwrite',
        overwriteConfirm: 'This skill was modified locally. Overwriting backs up the old file first. Continue?',
        cancel: 'Cancel',
        installing: 'Installing...',
        installedOk: 'Skill installed: {path}',
        backupAt: 'Backup: {path}',
        installedVersion: 'Installed version',
        bundledVersion: 'Bundled version',
        legacyDuplicate: 'A copy also exists at the old location (~/.codex/skills); you can remove it by hand.',
        duplicateOf: 'Same folder as {target}; installing once is enough.',
        customPlaceholder: '/full/path/to/skills',
        customHint: 'Enter the full path of your tool\'s skills folder. The skill is installed into colab-blender/ inside it.',
        customInvalid: 'This folder does not exist or is not a full (absolute) path. Enter the full path of an existing folder.',
        targets: {
          claude: 'Claude Code',
          codex: 'Codex',
          antigravity: 'Antigravity',
          custom: 'Custom folder',
        },
        states: {
          not_installed: 'Not installed',
          up_to_date: 'Up to date',
          update_available: 'Update available',
          locally_modified: 'Modified locally',
          managed_externally: 'Managed externally',
          tool_not_installed: 'Tool not found',
          newer_installed: 'Newer version installed',
          invalid_path: 'Invalid folder',
        },
      },
    },
    errors: {
      authExpired: 'Authentication expired. Reconnect your Google account in Settings.',
      activeVmsBlock: 'Stop active VMs before switching or removing the active account.',
      oauthCancelled: 'Google sign-in was cancelled.',
      oauthTimeout: 'Browser sign-in timed out. Please try again.',
      serviceSleeping: 'Service is sleeping. Start it before sending requests.',
      timeout: 'Request timed out. Check your connection and Colab status, then retry.',
      connectionRefused: 'Could not connect to the local API server. Make sure it is running.',
      accountNotFound: 'Account not found. Refresh the account list and try again.',
      alreadyStopped: 'This machine is already stopped.',
      stopFailed: 'Could not stop the machine. Check Logs for details.',
      invalidPort: 'Port must be between 1 and 65535.',
      portInUse: 'This port is already used by another application. Choose a different port in Settings.',
      workerError: 'The service returned an error. Check Logs for details.',
      streamError: 'The model server returned an error. Try again.',
      rateLimited: 'Too many requests. Wait a moment and try again.',
      httpServer: 'The service returned an error (HTTP {status}). Check Logs for details.',
      stopMayRun: 'Could not stop the Colab VM. It may still be running and using CU; try Stop again.',
      killAllPartial: 'Some VMs could not be stopped and may still be using CU. Try Stop again.',
      duplicateGuard: 'The existing session for this service could not be stopped. Start was cancelled to avoid a duplicate VM; stop it first, then retry.',
      updateCheckFailed: 'Could not check for updates. Check your connection and try again.',
      updateDownloadFailed: 'Could not download the update. Check your connection and try again.',
      updateFileInvalid: 'The downloaded update file is incomplete or corrupted. Try again.',
      updateNoAsset: 'No downloadable package was found for this platform. Update manually from the GitHub Releases page.',
      updateUnverified: 'This release has no checksum or signature to verify, so it was not installed. Download it manually from the GitHub Releases page.',
      updateVerificationFailed: 'The downloaded update did not pass verification and was not installed. Try again later, or download it manually from the GitHub Releases page.',
      bindFailed: 'Could not start the local API or MCP server on this port. Try a different port in Settings (ports below 1024 may need extra permissions).',
      oauthConfigMissing: 'Google sign-in is not set up: no OAuth client configuration was found. Install google-colab-cli or add an oauth_config.json to the app\'s config folder.',
      oauthFailed: 'Google sign-in could not be completed. Start sign-in again and approve access in the browser.',
      cliTokenMissing: 'No google-colab-cli sign-in was found on this computer. Sign in with the CLI first, or add the account with Google instead.',
      modelInvalid: 'Enter both a model ID and a Hugging Face repo.',
      modelNotFound: 'This custom model no longer exists. Refresh the model list.',
      updateInstallFailed: 'The update could not be installed. Try again, or download it manually from the GitHub Releases page.',
      updateSourceDirty: 'This copy of the app has uncommitted local changes, so it was not updated. Commit or stash them, or download the release manually.',
      updateUpToDate: 'You are already on the latest version.',
      blenderModelNotAllowed: 'This Blender version is not supported. Choose one of the built-in Blender versions from the list.',
      blenderGpuMismatch: 'The running Blender session uses a different GPU. It was left running to keep your scene; stop Blender first to switch GPUs.',
      driveNotMounted: 'Google Drive is not connected to this VM. Turn on Drive mounting and restart Blender, or use a local path.',
      skillInstallFailed: 'The skill file could not be installed. Check that the folder is writable and try again.',
      skillManagedExternally: 'This skill location is managed outside the app (for example, a symbolic link), so it was not changed.',
      skillLocallyModified: 'The installed skill file was edited by hand. Confirm to overwrite it; a backup of the current file is kept.',
      cliShimInstallFailed: 'The command-line shortcut could not be installed. Check that the folder is writable and try again.',
      workerTokenDeliveryFailed: 'The service access key could not be delivered to the Colab VM. Try restarting the service.',
      hfTokenRequired: 'This gated model requires a Hugging Face token. Add your token and accept the model license.',
      hfTokenInvalid: 'Your saved Hugging Face token is invalid or expired. Update your token in Settings.',
      hfTokenScopeInsufficient: 'Your fine-grained Hugging Face token lacks permission to read public gated repositories. Enable gated-repo read access on the token (or use a Read token) and update it in Settings.',
      hfAccessDenied: 'Your Hugging Face account does not have access to this model. Accept its license terms on the model page.',
      hfRepoNotFound: 'The model repository was not found on Hugging Face or is private. Check the repo name and token access.',
      hfPreflightFailed: 'Could not verify Hugging Face access right now. Check your connection and try again.',
      jobPathNotAllowed: 'That log path is outside the job log folders in Settings.',
      backupInvalid: 'The backup file could not be read or has an unsupported layout.',
      externalEndpointInvalid: 'The external endpoint configuration is invalid.',
      generic: 'Action could not be completed. Check Logs for details.',
    },
  },
};
