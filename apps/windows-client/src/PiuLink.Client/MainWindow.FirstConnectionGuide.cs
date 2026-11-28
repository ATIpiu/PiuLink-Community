using System.Globalization;
using System.IO;
using System.Security;
using System.Windows;
using Microsoft.Win32;

namespace PiuLink.Client;

public partial class MainWindow
{
    private const string GuideKey = @"Software\ATIPiu Labs\PiuLink Client";
    private bool _guideUsed;

    private static bool GuideWasDismissed()
    {
        try
        {
            using var key = Registry.CurrentUser.OpenSubKey(GuideKey);
            return key?.GetValue("FirstConnectionGuideDismissed") is 1;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or SecurityException)
        {
            return false;
        }
    }

    private void Guide_Collapsed(object sender, RoutedEventArgs e)
    {
        _guideUsed = true;
        try
        {
            using var key = Registry.CurrentUser.CreateSubKey(GuideKey);
            key.SetValue("FirstConnectionGuideDismissed", 1);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or SecurityException)
        {
            // The guide still closes for this session if the preference cannot be saved.
        }
    }

    private void GuideEnterAddress_Click(object sender, RoutedEventArgs e)
    {
        FirstConnectionGuide.IsExpanded = false;
        ConnectAddress.BringIntoView();
        ConnectAddress.Focus();
    }

    private void ShowGuide_Click(object sender, RoutedEventArgs e)
    {
        _guideUsed = true;
        OpenSection("Home");
        FirstConnectionGuide.IsExpanded = true;
        FirstConnectionGuide.BringIntoView();
        GuideEnterAddress.Focus();
    }

    private void RefreshGuideLanguage()
    {
        var culture = CultureInfo.CurrentUICulture;
        var copy = culture.TwoLetterISOLanguageName switch
        {
            "zh" when culture.Name is "zh-TW" or "zh-HK" or "zh-MO" or "zh-Hant" =>
                ("第一次使用 PiuLink？", "想看另一台電腦的桌面？請對方在那台電腦開啟 PiuLink，將邀請連結傳給你。貼到本頁上方並連線。如果看到四位數字，請告訴對方，讓對方在那台電腦確認。", "輸入對方的邀請連結", "想用平板或其他裝置操作這台電腦？開啟邀請設定，啟用邀請並複製連結。將連結貼到另一台裝置的 PiuLink，再連線。如果那台裝置顯示四位數字，請回到這台電腦輸入並確認。", "開啟邀請設定"),
            "zh" => ("第一次用 PiuLink？", "想看另一台电脑的桌面？请对方在那台电脑打开 PiuLink，把邀请链接发给你。粘贴到本页上方并连接。如果出现四位数字，告诉对方，让对方在那台电脑上确认。", "填写对方的邀请链接", "想用平板或其他设备操作这台电脑？打开邀请设置，开启邀请并复制链接。把链接粘贴到另一台设备的 PiuLink 里，然后连接。如果那台设备显示四位数字，回到这台电脑输入并确认。", "打开邀请设置"),
            "ja" => ("PiuLink を初めて使う方へ", "別のパソコンを操作するには、そのパソコンから PiuLink の招待リンクを送ってもらい、上の欄に貼り付けて接続します。4 桁の数字が表示されたら相手に伝え、相手のパソコンで確認してもらいます。", "招待リンクを入力", "タブレットなどからこのパソコンを操作するには、招待設定でリンクをコピーし、もう一方の端末で開きます。そこに表示された 4 桁の数字をこのパソコンに入力して確認します。", "招待設定を開く"),
            "ko" => ("PiuLink가 처음이신가요?", "다른 컴퓨터를 제어하려면 상대방에게 그 컴퓨터의 PiuLink 초대 링크를 요청하세요. 위에 붙여넣고 연결하세요. 네 자리 숫자가 뜨면 상대방에게 알려 주고 그 컴퓨터에서 확인하도록 하세요.", "초대 링크 입력", "태블릿 등에서 이 컴퓨터를 제어하려면 초대 설정에서 링크를 복사한 뒤 다른 기기에서 여세요. 그 기기에 네 자리 숫자가 뜨면 이 컴퓨터에 입력하고 확인하세요.", "초대 설정 열기"),
            "de" => ("Zum ersten Mal mit PiuLink verbinden", "Um einen anderen PC zu steuern, lass dir von dort einen PiuLink-Einladungslink schicken. Füge ihn oben ein und verbinde dich. Erscheint ein vierstelliger Code, muss die Person am anderen PC ihn dort eingeben und bestätigen.", "Einladungslink eingeben", "Um diesen PC vom Tablet oder einem anderen Gerät aus zu steuern, kopiere den Link in den Einladungseinstellungen und öffne ihn auf dem anderen Gerät. Gib dessen vierstelligen Code hier ein und bestätige ihn.", "Einladungseinstellungen öffnen"),
            "fr" => ("Première connexion avec PiuLink", "Pour contrôler un autre ordinateur, demandez à la personne devant celui-ci de vous envoyer un lien PiuLink. Collez-le en haut de cette page et connectez-vous. Si un code à quatre chiffres apparaît, communiquez-le à cette personne pour qu’elle le confirme sur son ordinateur.", "Saisir le lien reçu", "Pour contrôler cet ordinateur depuis une tablette ou un autre appareil, copiez le lien dans les réglages d’invitation et ouvrez-le sur l’autre appareil. Si quatre chiffres y apparaissent, saisissez-les et confirmez ici.", "Ouvrir les réglages d’invitation"),
            "es" => ("Tu primera conexión con PiuLink", "Para controlar otra computadora, pide que te envíen un enlace de invitación desde PiuLink en esa computadora. Pégalo arriba y conéctate. Si aparecen cuatro dígitos, compártelos con la otra persona para que los confirme allí.", "Ingresar el enlace recibido", "Para controlar esta computadora desde una tablet u otro dispositivo, copia el enlace en los ajustes de invitación y ábrelo en el otro dispositivo. Si allí aparecen cuatro dígitos, ingrésalos y confirma aquí.", "Abrir los ajustes de invitación"),
            "pt" => ("Sua primeira conexão com o PiuLink", "Para controlar outro computador, peça à pessoa que envie um link de convite pelo PiuLink daquele computador. Cole o link acima e conecte-se. Se aparecerem quatro dígitos, informe-os à pessoa para ela confirmar no computador dela.", "Inserir o link recebido", "Para controlar este computador por um tablet ou outro dispositivo, copie o link nas configurações de convite e abra-o no outro dispositivo. Se aparecerem quatro dígitos lá, digite-os e confirme aqui.", "Abrir configurações de convite"),
            "ru" => ("Первое подключение через PiuLink", "Чтобы управлять другим компьютером, попросите прислать приглашение из PiuLink на том компьютере. Вставьте ссылку в поле выше и подключитесь. Если появится код из четырёх цифр, передайте его человеку за тем компьютером для подтверждения.", "Ввести ссылку приглашения", "Чтобы управлять этим компьютером с планшета или другого устройства, скопируйте ссылку в настройках приглашений и откройте её на другом устройстве. Если там появятся четыре цифры, введите их на этом компьютере и подтвердите.", "Открыть настройки приглашений"),
            "pl" => ("Pierwsze połączenie z PiuLink", "Aby sterować innym komputerem, poproś o link z zaproszeniem z aplikacji PiuLink na tamtym komputerze. Wklej go powyżej i połącz się. Jeśli pojawią się cztery cyfry, przekaż je osobie przy tamtym komputerze do zatwierdzenia.", "Wpisz otrzymany link", "Aby sterować tym komputerem z tabletu lub innego urządzenia, skopiuj link w ustawieniach zaproszeń i otwórz go na drugim urządzeniu. Jeśli pojawią się tam cztery cyfry, wpisz je i zatwierdź tutaj.", "Otwórz ustawienia zaproszeń"),
            "tr" => ("PiuLink ile ilk bağlantınız", "Başka bir bilgisayarı kontrol etmek için o bilgisayardaki kişiden PiuLink üzerinden bir davet bağlantısı isteyin. Bağlantıyı yukarıya yapıştırıp bağlanın. Dört haneli bir kod çıkarsa diğer kişiye iletin ve kendi bilgisayarında onaylamasını isteyin.", "Davet bağlantısını gir", "Bu bilgisayarı tabletten veya başka bir cihazdan kontrol etmek için davet ayarlarından bağlantıyı kopyalayıp diğer cihazda açın. Orada dört haneli bir kod çıkarsa bu bilgisayara girip onaylayın.", "Davet ayarlarını aç"),
            _ => ("First time using PiuLink?", "To control another computer, ask the person at that computer to send you an invitation link from PiuLink. Paste it above and connect. If four digits appear, tell the other person so they can enter and confirm them on their computer.", "Enter the invitation link", "To control this computer from a tablet or another device, enable invitations, copy the link, and paste it into PiuLink on the other device to connect. If four digits appear there, enter and confirm them on this computer.", "Open invitation settings")
        };
        (FirstConnectionGuide.Header, GuideConnectText.Text, GuideEnterAddress.Content,
            GuideReceiveText.Text, GuideOpenAccess.Content) = copy;
        ShowFirstConnectionGuide.Content = FirstConnectionGuide.Header;
    }
}
