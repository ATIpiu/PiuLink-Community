using System;
using System.Drawing;
using System.Net;
using System.IO;
using System.Windows.Forms;
using System.Threading.Tasks;
using System.Threading;

public class Handoff : Form {
 TextBox link=new TextBox();
 Label status;
 Button receive,send;
 CheckBox consent=new CheckBox();
 CancellationTokenSource cancel;
 Label Note(string text,int y,int h,int size,bool bold){
 var l=new Label{Text=text,Left=28,Top=y,Width=500,Height=h,Font=new Font("Microsoft YaHei UI",size,bold?FontStyle.Bold:FontStyle.Regular),ForeColor=Color.FromArgb(26,48,74)};
 Controls.Add(l);return l;
 }
 Button ActionButton(string title,int y,EventHandler handler){
 var b=new Button{Text=title,Left=28,Top=y,Width=500,Height=40,FlatStyle=FlatStyle.Flat,BackColor=Color.FromArgb(22,95,165),ForeColor=Color.White,Enabled=false};
 b.Click+=handler;Controls.Add(b);return b;
 }
 public Handoff(){
 Text="PiuLink Assist  ·  文件收发";Font=new Font("Microsoft YaHei UI",10);BackColor=Color.White;ClientSize=new Size(556,502);FormBorderStyle=FormBorderStyle.FixedDialog;MaximizeBox=false;StartPosition=FormStartPosition.CenterScreen;
 Note("PiuLink  /  售后文件收发",20,42,17,true);
 Note("主要用于接收客服提供的补丁和测试版本。请核对链接来源，文件保存后不会自动运行。发送时只复制你选中的文件，目标共享目录中的其他人也可能看到它。",72,76,10,false);
 Note("本工具不申请管理员权限，不开放终端，不会自动读取日志。",152,32,10,false);
 consent.SetBounds(28,188,500,30);consent.Text="我已了解收发方式和风险";Controls.Add(consent);
 consent.CheckedChanged+=delegate{receive.Enabled=send.Enabled=consent.Checked;};
 Note("接收  ·  粘贴客服提供的 HTTPS 文件直链",238,30,10,true);
 link.SetBounds(28,269,500,30);Controls.Add(link);
 receive=ActionButton("选择保存位置并下载",309,Receive);
 Note("发送  ·  需已有双方可访问的共享文件夹或同步盘",371,28,10,true);
 send=ActionButton("选择一个文件并复制到共享目录",401,SendFile);
 status=Note("等待选择。关闭窗口可取消正在进行的复制。",455,42,9,false);
 FormClosing+=delegate(object sender,FormClosingEventArgs e){if(cancel!=null){e.Cancel=true;cancel.Cancel();status.Text="正在取消，请稍候…";}};
 }
 public const long MaxTransferBytes = 512L * 1024L * 1024L;
 public static async Task Copy(Stream input,string dst,CancellationToken token){
 string tmp=dst+"."+Guid.NewGuid().ToString("N")+".part";
 try{
 using(var f=new FileStream(tmp,FileMode.CreateNew,FileAccess.Write,FileShare.None,81920,true)){
 byte[] buf=new byte[81920];
 long total=0;
 int read;
 while((read=await input.ReadAsync(buf,0,buf.Length,token))>0){
 total+=read;
 if(total>MaxTransferBytes)throw new IOException("文件超过 512 MiB 上限，已中止传输。");
 await f.WriteAsync(buf,0,read,token);
 }
 }
 token.ThrowIfCancellationRequested();File.Move(tmp,dst);
 }finally{if(File.Exists(tmp))File.Delete(tmp);}
 }
 async void Transfer(string path,Uri url,string dst){
 if(File.Exists(dst)){status.Text="文件已存在，请换一个文件名。";return;}
 if(MessageBox.Show(this,(url==null?"发送文件："+path:"下载地址："+url.AbsoluteUri)+"\n\n保存到："+dst+"\n\n确认继续？","核对文件与位置",MessageBoxButtons.YesNo,MessageBoxIcon.Question,MessageBoxDefaultButton.Button2)!=DialogResult.Yes)return;
 consent.Enabled=receive.Enabled=send.Enabled=link.Enabled=false;cancel=new CancellationTokenSource();status.Text="正在传输…";
 try{
 var ct=cancel.Token;
 await Task.Run(async delegate{
 if(url==null){using(var f=File.OpenRead(path))await Copy(f,dst,ct);}
 else{
 var req=(HttpWebRequest)WebRequest.Create(url);req.AllowAutoRedirect=false;req.Timeout=20000;req.ReadWriteTimeout=30000;
 using(ct.Register(req.Abort))
 using(var response=(HttpWebResponse)req.GetResponse()){
 if(response.StatusCode!=HttpStatusCode.OK||(response.ContentType??"").StartsWith("text/html",StringComparison.OrdinalIgnoreCase))throw new IOException("请使用无需跳转的文件直链。");
 if(response.ContentLength>MaxTransferBytes)throw new IOException("文件大小超过 512 MiB 上限。");
 using(var stream=response.GetResponseStream())await Copy(stream,dst,ct);
 }
 }
 });
 status.Text=url==null?"已复制。请另行确认共享盘同步及客服收件状态。":"已保存。运行前请核对文件来源和数字签名。";
 }catch(Exception ex){status.Text=cancel.IsCancellationRequested?"已取消。":"未完成："+ex.Message;}
 finally{cancel.Dispose();cancel=null;consent.Enabled=receive.Enabled=send.Enabled=link.Enabled=true;}
 }
 void Receive(object sender,EventArgs e){
 Uri uri;if(!Uri.TryCreate(link.Text.Trim(),UriKind.Absolute,out uri)||uri.Scheme!="https"||uri.UserInfo.Length>0){status.Text="请提供不含账号密码的 HTTPS 直链。";return;}
 using(var d=new SaveFileDialog{FileName=Path.GetFileName(uri.AbsolutePath),OverwritePrompt=false,Title="另存为新文件"}){
 if(d.ShowDialog(this)==DialogResult.OK)Transfer(null,uri,d.FileName);}
 }
 void SendFile(object sender,EventArgs e){
 using(var f=new OpenFileDialog{Title="选择要交给客服的文件"})
 using(var d=new FolderBrowserDialog{Description="请选择你和客服已有的共享文件夹或同步目录"}){
 if(f.ShowDialog(this)==DialogResult.OK&&d.ShowDialog(this)==DialogResult.OK)Transfer(f.FileName,null,Path.Combine(d.SelectedPath,Path.GetFileName(f.FileName)));}
 }
 [STAThread] public static void Main(){
 try{ServicePointManager.SecurityProtocol=(SecurityProtocolType)3072|(SecurityProtocolType)12288;}
 catch(NotSupportedException){ServicePointManager.SecurityProtocol=(SecurityProtocolType)3072;}
 Application.EnableVisualStyles();Application.Run(new Handoff());
 }
}
