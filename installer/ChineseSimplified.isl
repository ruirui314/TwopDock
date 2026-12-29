; Simplified Chinese language overlay for Inno Setup 6
; Chained after compiler:Default.isl so unlisted messages fall back cleanly.

[LangOptions]
LanguageName=简体中文
LanguageID=$0804
LanguageCodePage=936
DialogFontName=Microsoft YaHei UI
DialogFontSize=9

[Messages]
SetupAppTitle=安装
SetupWindowTitle=安装 - %1
UninstallAppTitle=卸载
UninstallAppFullTitle=%1 卸载

ButtonBack=< 上一步(&B)
ButtonNext=下一步(&N) >
ButtonInstall=安装(&I)
ButtonOK=确定
ButtonCancel=取消
ButtonYes=是(&Y)
ButtonYesToAll=全是(&A)
ButtonNo=否(&N)
ButtonNoToAll=全否(&O)
ButtonFinish=完成(&F)
ButtonBrowse=浏览(&B)...
ButtonWizardBrowse=浏览(&R)...
ButtonNewFolder=新建文件夹(&M)

ClickNext=单击“下一步”继续，或单击“取消”退出安装程序。
ClickFinish=单击“完成”退出安装程序。

ExitSetupTitle=退出安装程序
ExitSetupMessage=安装尚未完成。如果现在退出，程序将不会被安装。%n%n您可以稍后再次运行安装程序以完成安装。%n%n退出安装程序吗？

WelcomeLabel1=欢迎使用 [name] 安装向导
WelcomeLabel2=这将在您的计算机上安装 [name/ver]。%n%n建议您在继续之前关闭所有其他应用程序。

WizardLicense=许可协议
LicenseLabel=请阅读以下重要信息后再继续。
LicenseLabel3=请仔细阅读以下许可协议。您在继续安装前必须接受此协议的条款。
LicenseAccepted=我接受协议(&A)
LicenseNotAccepted=我不接受协议(&D)

WizardSelectDir=选择目标位置
SelectDirDesc=您想将 [name] 安装在什么位置？
SelectDirLabel3=安装程序将把 [name] 安装在下列文件夹中。
SelectDirBrowseLabel=如要继续，请单击“下一步”。如果您想选择其他文件夹，请单击“浏览”。
DiskSpaceGBLabel=至少需要 [gb] GB 的可用磁盘空间。
DiskSpaceMBLabel=至少需要 [mb] MB 的可用磁盘空间。

WizardSelectTasks=选择附加任务
SelectTasksDesc=您想要执行哪些附加任务？
SelectTasksLabel2=选择在安装 [name] 时安装程序应执行的附加任务，然后单击“下一步”。

WizardReady=准备安装
ReadyLabel1=安装程序现已准备就绪，可以开始在您的计算机上安装 [name]。
ReadyLabel2a=单击“安装”继续此安装程序，或如果您想查看或更改任何设置，请单击“上一步”。
ReadyLabel2b=单击“安装”继续此安装程序。
ReadyMemoDir=目标位置：
ReadyMemoTasks=附加任务：

WizardInstalling=正在安装
InstallingLabel=请稍候，安装程序正在您的计算机上安装 [name]。

FinishedHeadingLabel=[name] 安装向导完成
FinishedLabelNoIcons=安装程序已在您的计算机上完成了 [name] 的安装。
FinishedLabel=安装程序已在您的计算机上完成了 [name] 的安装。您可以通过选择已安装的快捷方式来启动此应用程序。
RunEntryShellExec=运行 %1

StatusExtractFiles=正在提取文件...
StatusCreateIcons=正在创建快捷方式...
StatusRunProgram=正在完成安装...
StatusUninstalling=正在卸载 %1...

ConfirmUninstall=您确实要完全移除 %1 及其所有组件吗？
UninstallStatusLabel=请稍候，正在从您的计算机中移除 %1。
UninstalledAll=%1 已成功从您的计算机中移除。
UninstalledMost=%1 卸载完成。%n%n有些元素未能移除，您可以手动删除它们。
