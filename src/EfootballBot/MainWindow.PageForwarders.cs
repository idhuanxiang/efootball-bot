using System.Windows;
using System.Windows.Controls;
using System.Windows.Shapes;

// ===========================================================================
// 独立页面控件转发（MainWindow.PageForwarders.cs）：
//   保持既有 partial 业务代码零改动访问已拆出页面的命名控件。
// ===========================================================================

namespace EfootballBot;

public partial class MainWindow
{
    // StatusBar
    private TextBlock TxtVersionChip => StatusBar.TxtVersionChip;

    // FeedbackPage
    private TextBox TxtDiagNote => FeedbackPanel.TxtDiagNote;
    private TextBlock TxtDiagStatus => FeedbackPanel.TxtDiagStatus;
    private Button BtnDiagReport => FeedbackPanel.BtnDiagReport;
    private Button BtnOpenDiagFolder => FeedbackPanel.BtnOpenDiagFolder;
    private TextBlock TxtIssueUrl => FeedbackPanel.TxtIssueUrl;

    // GitHubPage
    private Button BtnFastGithubAction => GitHubPanel.BtnFastGithubAction;
    private Button BtnFastGithubMirrorApply => GitHubPanel.BtnFastGithubMirrorApply;
    private Button BtnFastGithubMirrorProbe => GitHubPanel.BtnFastGithubMirrorProbe;
    private Button BtnFastGithubPanel => GitHubPanel.BtnFastGithubPanel;
    private Button BtnFastGithubProbe => GitHubPanel.BtnFastGithubProbe;
    private Button BtnGithubCancel => GitHubPanel.BtnGithubCancel;
    private Button BtnGithubMeasure => GitHubPanel.BtnGithubMeasure;
    private ComboBox CbFastGithubMirror => GitHubPanel.CbFastGithubMirror;
    private Ellipse DotFastGithub => GitHubPanel.DotFastGithub;
    private ListView LvGithub => GitHubPanel.LvGithub;
    private TextBlock TxtFastGithubMirrorState => GitHubPanel.TxtFastGithubMirrorState;
    private TextBlock TxtFastGithubState => GitHubPanel.TxtFastGithubState;
    private TextBlock TxtFastGithubStatus => GitHubPanel.TxtFastGithubStatus;
    private TextBlock TxtGithubSummary => GitHubPanel.TxtGithubSummary;

    // UpdatePage
    private Button BtnApplyUpdate => UpdatePanel.BtnApplyUpdate;
    private Button BtnCheckUpdate => UpdatePanel.BtnCheckUpdate;
    private Border ChangelogBox => UpdatePanel.ChangelogBox;
    private CheckBox ChkAutoDownloadInstall => UpdatePanel.ChkAutoDownloadInstall;
    private CheckBox ChkCheckOnStartup => UpdatePanel.ChkCheckOnStartup;
    private CheckBox ChkIncludePrerelease => UpdatePanel.ChkIncludePrerelease;
    private ComboBox CmbChangelogVersion => UpdatePanel.CmbChangelogVersion;
    private ProgressBar PbUpdate => UpdatePanel.PbUpdate;
    private TextBox TxtChangelog => UpdatePanel.TxtChangelog;
    private TextBox TxtChangelogHistory => UpdatePanel.TxtChangelogHistory;
    private TextBlock TxtCurrentVersion => UpdatePanel.TxtCurrentVersion;
    private TextBlock TxtUpdateChannel => UpdatePanel.TxtUpdateChannel;
    private TextBlock TxtUpdateRepo => UpdatePanel.TxtUpdateRepo;
    private TextBlock TxtUpdateStatus => UpdatePanel.TxtUpdateStatus;

    // NetworkPage
    private Button BtnNetOvRefresh => NetworkPanel.BtnNetOvRefresh;
    private TextBlock TxtNetOvGame => NetworkPanel.TxtNetOvGame;
    private TextBlock TxtNetOvGh => NetworkPanel.TxtNetOvGh;
    private TextBlock TxtNetOvUpd => NetworkPanel.TxtNetOvUpd;
    private Button BtnMeasureAll => NetworkPanel.BtnMeasureAll;
    private Button BtnMeasureCancel => NetworkPanel.BtnMeasureCancel;
    private TextBox TxtFilterMs => NetworkPanel.TxtFilterMs;
    private TextBox TxtServerFilter => NetworkPanel.TxtServerFilter;
    private DataGrid LvServers => NetworkPanel.LvServers;
    private TextBox TxtAddTarget => NetworkPanel.TxtAddTarget;
    private Button BtnAddTarget => NetworkPanel.BtnAddTarget;
    private Button BtnRemoveTarget => NetworkPanel.BtnRemoveTarget;
    private TextBlock TxtServerSummary => NetworkPanel.TxtServerSummary;
    private Ellipse DotInGame => NetworkPanel.DotInGame;
    private TextBlock TxtInGameState => NetworkPanel.TxtInGameState;
    private Button BtnInGameMonitor => NetworkPanel.BtnInGameMonitor;
    private Button BtnInGameOverlay => NetworkPanel.BtnInGameOverlay;
    private Button BtnFixFullscreen => NetworkPanel.BtnFixFullscreen;
    private TextBlock TxtIgDelay => NetworkPanel.TxtIgDelay;
    private TextBlock TxtIgDelayCap => NetworkPanel.TxtIgDelayCap;
    private TextBlock TxtIgLoss => NetworkPanel.TxtIgLoss;
    private TextBlock TxtIgRemote => NetworkPanel.TxtIgRemote;
    private TextBlock TxtIgRegion => NetworkPanel.TxtIgRegion;
    private Canvas CvIgSpark => NetworkPanel.CvIgSpark;
    private TextBlock TxtIgDetail => NetworkPanel.TxtIgDetail;
    private StackPanel SpRecentMatches => NetworkPanel.SpRecentMatches;
    private Ellipse DotP2P => NetworkPanel.DotP2P;
    private TextBlock TxtP2PState => NetworkPanel.TxtP2PState;
    private Button BtnP2PToggle => NetworkPanel.BtnP2PToggle;
    private CheckBox ChkP2PTcp => NetworkPanel.ChkP2PTcp;
    private Button BtnUpdateHosts => NetworkPanel.BtnUpdateHosts;
    private Button BtnUpdateHostsRestore => NetworkPanel.BtnUpdateHostsRestore;
    private TextBlock TxtLineDetail => NetworkPanel.TxtLineDetail;

    // SettingsPage
    private StackPanel SettingsSearchHost => SettingsPanel.SettingsSearchHost;
    private CheckBox ChkSettingsModifiedOnly => SettingsPanel.ChkSettingsModifiedOnly;
    private TextBox TxtSettingsSearch => SettingsPanel.TxtSettingsSearch;
    private TextBlock TxtSettingsSearchHint => SettingsPanel.TxtSettingsSearchHint;
    private StackPanel SettingsSearchResults => SettingsPanel.SettingsSearchResults;
    private RadioButton RbSetImportant => SettingsPanel.RbSetImportant;
    private RadioButton RbSetDisplay => SettingsPanel.RbSetDisplay;
    private RadioButton RbSetInput => SettingsPanel.RbSetInput;
    private RadioButton RbSetDaily => SettingsPanel.RbSetDaily;
    private RadioButton RbSetDev => SettingsPanel.RbSetDev;
    private StackPanel SetTabImportant => SettingsPanel.SetTabImportant;
    private CheckBox ChkBackgroundParking => SettingsPanel.ChkBackgroundParking;
    private CheckBox ChkHumanPacing => SettingsPanel.ChkHumanPacing;
    private CheckBox ChkVirtualDisplay => SettingsPanel.ChkVirtualDisplay;
    private CheckBox ChkScheduleEnabled => SettingsPanel.ChkScheduleEnabled;
    private TextBox TxtScheduleStart => SettingsPanel.TxtScheduleStart;
    private TextBox TxtScheduleEnd => SettingsPanel.TxtScheduleEnd;
    private TextBox TxtScheduleCap => SettingsPanel.TxtScheduleCap;
    private TextBox TxtScheduleDrift => SettingsPanel.TxtScheduleDrift;
    private TextBlock TxtScheduleError => SettingsPanel.TxtScheduleError;
    private CheckBox ChkPmAutoAdvance => SettingsPanel.ChkPmAutoAdvance;
    private TextBox TxtIdleMin => SettingsPanel.TxtIdleMin;
    private TextBox TxtIdleMax => SettingsPanel.TxtIdleMax;
    private TextBlock TxtIdleError => SettingsPanel.TxtIdleError;
    private CheckBox ChkHotkeyEnabled => SettingsPanel.ChkHotkeyEnabled;
    private Button BtnRecordHotkeyMain => SettingsPanel.BtnRecordHotkeyMain;
    private TextBlock LblHotkeyMain => SettingsPanel.LblHotkeyMain;
    private StackPanel SetTabDisplay => SettingsPanel.SetTabDisplay;
    private ComboBox CmbCaptureMode => SettingsPanel.CmbCaptureMode;
    private CheckBox ChkVisionSidecar => SettingsPanel.ChkVisionSidecar;
    private TextBlock TxtVisionSidecarState => SettingsPanel.TxtVisionSidecarState;
    private ComboBox CmbOcrEngine => SettingsPanel.CmbOcrEngine;
    private FrameworkElement PnlUnlimitedOcr => SettingsPanel.PnlUnlimitedOcr;
    private TextBox TxtUnlimitedOcrEndpoint => SettingsPanel.TxtUnlimitedOcrEndpoint;
    private ComboBox CmbOcrInterval => SettingsPanel.CmbOcrInterval;
    private ComboBox CmbOcrPerf => SettingsPanel.CmbOcrPerf;
    private ComboBox CmbPreviewInterval => SettingsPanel.CmbPreviewInterval;
    private CheckBox ChkPageTransition => SettingsPanel.ChkPageTransition;
    private StackPanel SetTabInput => SettingsPanel.SetTabInput;
    private ComboBox CmbPadBackend => SettingsPanel.CmbPadBackend;
    private TextBlock TxtPadBackendState => SettingsPanel.TxtPadBackendState;
    private Button BtnProxyInstall => SettingsPanel.BtnProxyInstall;
    private Button BtnProxyRemove => SettingsPanel.BtnProxyRemove;
    private Button BtnProxyRefresh => SettingsPanel.BtnProxyRefresh;
    private Button BtnProxyPick => SettingsPanel.BtnProxyPick;
    private CheckBox ChkPadTakeover => SettingsPanel.ChkPadTakeover;
    private StackPanel SetTabDaily => SettingsPanel.SetTabDaily;
    private CheckBox ChkAutoClose => SettingsPanel.ChkAutoClose;
    private CheckBox ChkMinimizeTray => SettingsPanel.ChkMinimizeTray;
    private TextBox TxtWebhookUrl => SettingsPanel.TxtWebhookUrl;
    private TextBox TxtNotifyName => SettingsPanel.TxtNotifyName;
    private CheckBox ChkNotifyStop => SettingsPanel.ChkNotifyStop;
    private CheckBox ChkNotifyError => SettingsPanel.ChkNotifyError;
    private CheckBox ChkNotifyMatch => SettingsPanel.ChkNotifyMatch;
    private CheckBox ChkNotifyMaxed => SettingsPanel.ChkNotifyMaxed;
    private CheckBox ChkNotifyWarn => SettingsPanel.ChkNotifyWarn;
    private CheckBox ChkNotifySummary => SettingsPanel.ChkNotifySummary;
    private TextBox TxtNotifyMerge => SettingsPanel.TxtNotifyMerge;
    private TextBox TxtNotifyDaily => SettingsPanel.TxtNotifyDaily;
    private TextBox TxtNotifySummaryMin => SettingsPanel.TxtNotifySummaryMin;
    private Button BtnNotifyTest => SettingsPanel.BtnNotifyTest;
    private TextBlock TxtNotifyTestResult => SettingsPanel.TxtNotifyTestResult;
    private CheckBox ChkMonitor => SettingsPanel.ChkMonitor;
    private TextBox TxtMonitorPort => SettingsPanel.TxtMonitorPort;
    private TextBox TxtMonitorToken => SettingsPanel.TxtMonitorToken;
    private CheckBox ChkFileLog => SettingsPanel.ChkFileLog;
    private CheckBox ChkShowRuntimeLog => SettingsPanel.ChkShowRuntimeLog;
    private TextBox TxtMaxLogFiles => SettingsPanel.TxtMaxLogFiles;
    private TextBox TxtLogRetentionDays => SettingsPanel.TxtLogRetentionDays;
    private ComboBox CmbFileLogLevel => SettingsPanel.CmbFileLogLevel;
    private Button BtnOpenLogFolder => SettingsPanel.BtnOpenLogFolder;
    private StackPanel SetTabDev => SettingsPanel.SetTabDev;
    private Button BtnStep => SettingsPanel.BtnStep;
    private CheckBox ChkDryRun => SettingsPanel.ChkDryRun;
    private CheckBox ChkCollectSuspicious => SettingsPanel.ChkCollectSuspicious;
    private ComboBox CmbSuspiciousThrottle => SettingsPanel.CmbSuspiciousThrottle;
    private Button BtnOpenSamples => SettingsPanel.BtnOpenSamples;
    private Button BtnManualSample => SettingsPanel.BtnManualSample;
    private CheckBox ChkTeachingEnabled => SettingsPanel.ChkTeachingEnabled;
    private ComboBox CmbTeachingMode => SettingsPanel.CmbTeachingMode;
    private TextBox TxtTeachingTrace => SettingsPanel.TxtTeachingTrace;

    // GameModulesPage
    private RadioButton RbPreMatch => PanelIntl.RbPreMatch;
    private RadioButton RbMyLeague => PanelIntl.RbMyLeague;
    private RadioButton RbWeekly => PanelIntl.RbWeekly;
    private RadioButton RbAiLadder => PanelIntl.RbAiLadder;
    private RadioButton RbStud => PanelIntl.RbStud;
    private StackPanel PreMatchContent => PanelIntl.PreMatchContent;
    private Button BtnLaunchGame => PanelIntl.BtnLaunchGame;
    private Button BtnOpenGameSettings => PanelIntl.BtnOpenGameSettings;
    private Button BtnOpenGameDir => PanelIntl.BtnOpenGameDir;
    private TextBlock TxtPreMatchPath => PanelIntl.TxtPreMatchPath;
    private StackPanel LeagueContent => PanelIntl.LeagueContent;
    private Button BtnStartMyLeague => PanelIntl.BtnStartMyLeague;
    private Button BtnPauseMyLeague => PanelIntl.BtnPauseMyLeague;
    private Button BtnManualMyLeague => PanelIntl.BtnManualMyLeague;
    private CheckBox ChkMuteMyLeague => PanelIntl.ChkMuteMyLeague;
    private TextBlock TxtHkIntlLeague => PanelIntl.TxtHkIntlLeague;
    private ComboBox CmbDifficulty => PanelIntl.CmbDifficulty;
    private EfootballBot.Views.StopConditionEditor StopMyLeagueMatches => PanelIntl.StopMyLeagueMatches;
    private EfootballBot.Views.StopConditionEditor StopMyLeagueKeyMatches => PanelIntl.StopMyLeagueKeyMatches;
    private CheckBox ChkOnlyKeyMatches => PanelIntl.ChkOnlyKeyMatches;
    private CheckBox ChkBuyExpBoost => PanelIntl.ChkBuyExpBoost;
    private ComboBox CmbExpBoostLevel => PanelIntl.CmbExpBoostLevel;
    private CheckBox ChkBuyCoachBoost => PanelIntl.ChkBuyCoachBoost;
    private CheckBox ChkBuyConditionBoost => PanelIntl.ChkBuyConditionBoost;
    private ComboBox CmbConditionLevel => PanelIntl.CmbConditionLevel;
    private CheckBox ChkAutoSwapMaxLevel => PanelIntl.ChkAutoSwapMaxLevel;
    private ComboBox CmbAutoSwapEvery => PanelIntl.CmbAutoSwapEvery;
    private Button BtnTestSwap => PanelIntl.BtnTestSwap;
    private StackPanel WeeklyContent => PanelIntl.WeeklyContent;
    private Button BtnStartWeekly => PanelIntl.BtnStartWeekly;
    private Button BtnPauseWeekly => PanelIntl.BtnPauseWeekly;
    private Button BtnManualWeekly => PanelIntl.BtnManualWeekly;
    private CheckBox ChkMuteWeekly => PanelIntl.ChkMuteWeekly;
    private TextBlock TxtHkIntlWeekly => PanelIntl.TxtHkIntlWeekly;
    private ComboBox CmbWeeklyLevel => PanelIntl.CmbWeeklyLevel;
    private EfootballBot.Views.StopConditionEditor StopWeeklyMatches => PanelIntl.StopWeeklyMatches;
    private ComboBox CmbWeeklyAfter => PanelIntl.CmbWeeklyAfter;
    private StackPanel AiLadderContent => PanelIntl.AiLadderContent;
    private Button BtnStartAiLadder => PanelIntl.BtnStartAiLadder;
    private Button BtnPauseAiLadder => PanelIntl.BtnPauseAiLadder;
    private Button BtnManualAiLadder => PanelIntl.BtnManualAiLadder;
    private CheckBox ChkMuteAiLadder => PanelIntl.ChkMuteAiLadder;
    private TextBlock TxtHkIntlLadder => PanelIntl.TxtHkIntlLadder;
    private ComboBox CmbAiStopAtDivision => PanelIntl.CmbAiStopAtDivision;
    private TextBox TxtAiStopAtRating => PanelIntl.TxtAiStopAtRating;
    private EfootballBot.Views.StopConditionEditor StopAiMatches => PanelIntl.StopAiMatches;
    private StackPanel StudContent => PanelIntl.StudContent;
    private Button BtnStartStud => PanelIntl.BtnStartStud;
    private Button BtnPauseStud => PanelIntl.BtnPauseStud;
    private Button BtnManualStud => PanelIntl.BtnManualStud;
    private CheckBox ChkMuteStud => PanelIntl.ChkMuteStud;
    private TextBlock TxtHkStud => PanelIntl.TxtHkStud;
    private RadioButton RbStudBuy => PanelIntl.RbStudBuy;
    private RadioButton RbStudTrain => PanelIntl.RbStudTrain;
    private StackPanel StudBuyContent => PanelIntl.StudBuyContent;
    private ComboBox CmbStudGkCount => PanelIntl.CmbStudGkCount;
    private TextBox TxtStudGkCount => PanelIntl.TxtStudGkCount;
    private ComboBox CmbStudOutfieldCount => PanelIntl.CmbStudOutfieldCount;
    private TextBox TxtStudOutfieldCount => PanelIntl.TxtStudOutfieldCount;
    private StackPanel StudTrainContent => PanelIntl.StudTrainContent;
    private CheckBox ChkStudTrainGk => PanelIntl.ChkStudTrainGk;
    private ComboBox CmbStudSkillCount => PanelIntl.CmbStudSkillCount;
    private TextBox TxtStudSkillCount => PanelIntl.TxtStudSkillCount;
}
