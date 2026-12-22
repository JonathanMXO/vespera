// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.IO;
using System.Linq;
using System.Threading;

namespace Larp
{
    static class MaintenanceTests
    {
        static bool Refused(Action attempt)
        {
            try { attempt(); return false; }
            catch (InvalidDataException) { return true; }
            catch (IOException) { return true; }
            catch (UnauthorizedAccessException) { return true; }
        }

        // Only the fixture directory owned by LauncherTests. No game or live updater.
        internal static void Check(string fixture,Action<string,string,string> same)
        {
            string root = Path.Combine(fixture,"maintenance");
            string logs = Directory.CreateDirectory(Path.Combine(root,"logs")).FullName;
            string op = Directory.CreateDirectory(Path.Combine(root,".update",Guid.NewGuid().ToString("N"))).FullName;
            string ticket = Path.Combine(op,"complete.v1");
            var token = CancellationToken.None;
            Action<string,bool> check = (name,ok) => same(name,ok.ToString(),"True");
            check("ordinary leap day",Evidence.Ordinary("larp-20240229-235959.log"));
            foreach (string name in new[] {"test59.log","play.log","larp-20250229-185331.log","larp-20260201-091245.log.bak"})
                check("keep "+name,!Evidence.Ordinary(name));
            check("two latest protected",!History.Over(1,History.Limit+1));
            check("at limit",!History.Over(7,History.Limit));
            check("size limit",History.Over(2,History.Limit+1));
            check("count limit",History.Over(8,0));
            check("separate siblings",!Inventory.Overlap(logs,logs+"-data"));
            check("nested custom path",Inventory.Overlap(logs,Path.Combine(logs,"saves")));
            foreach (string dir in new[] {"cache","profiles","data","screenshots","logs","saves",".update"})
            {
                string path = Path.Combine(root,dir,"larp-logs-123.zip");
                check("protected "+dir,Updater.Keeps(Path.Combine(dir,"a")) &&
                    !Evidence.Permitted(root,ticket,path,"update"));
            }
            foreach (string leaf in new[] {"release.zip.bak","resume.bin","staging","controls.ini","complete.v1"})
                check("exclude "+leaf,!Evidence.Permitted(root,ticket,Path.Combine(op,leaf),"update"));
            foreach (string name in new[] {"../escape","bin/../../outside","aux.txt","a:b","/root","bin//exe","out./a"})
                check("bad archive path "+name,Refused(delegate { Updater.Relative(name); }));
            check("download budget",Updater.DownloadBytes(5)==Updater.Margin+5);
            check("staging budget",Updater.StageBytes(20,4,2)==Updater.Margin+46);
            bool overflow = false;
            try { Updater.StageBytes(long.MaxValue,0,0); } catch (OverflowException) { overflow=true; }
            check("large archive refused",overflow);

            string controls = Path.Combine(root,"controls.ini");
            File.WriteAllText(controls,"custom");
            same("keep edits",Updater.Destination(root,"controls.ini","different"),controls+".new");
            File.WriteAllText(controls+".new","existing");
            check("pending controls block before apply",Refused(delegate { Updater.Destination(root,"controls.ini","different"); }));
            same("pending controls untouched",File.ReadAllText(controls+".new"),"existing");

            string zip = Path.Combine(op,"release.zip"), manifest = Path.Combine(op,"signed.txt");
            File.WriteAllText(zip,"payload");
            File.WriteAllText(manifest,"manifest");
            check("interrupted operation has no receipt",Refused(delegate { Evidence.Candidates(root,ticket,"update",token); }));
            Evidence a,b;
            using (var file = GuardedFile.Lock(zip,false)) a=Evidence.Capture(zip,file,token);
            using (var file = GuardedFile.Lock(manifest,false)) b=Evidence.Capture(manifest,file,token);
            Evidence.Seal(root,"update",ticket,new[] {a,b});
            check("closed operation",Evidence.Candidates(root,ticket,"update",token).Count==2);
            using (var hold = File.Open(zip,FileMode.Open,FileAccess.Read,FileShare.None))
                same("skip locked object",Evidence.Candidates(root,ticket,"update",token).Single().PathName,manifest);
            check("rescan after release",Evidence.Candidates(root,ticket,"update",token).Count==2);
            File.WriteAllText(zip,"changed");
            File.SetLastWriteTimeUtc(zip,a.Date);
            same("changed bytes with same date and size",Evidence.Candidates(root,ticket,"update",token).Single().PathName,manifest);
            check("wrong scope",Refused(delegate { Evidence.Candidates(root+"2",ticket,"update",token); }));
            check("retry only receipt entries",Evidence.Candidates(root,ticket,"update",token).Count == 1);
            var sorted = Enumerable.Range(0,10).Select(i=>new Evidence { Bytes=1,PathName=i.ToString() }).ToList();
            check("eight retained",History.Old(sorted).Count()==2);
            sorted[0].Bytes = History.Limit+1;
            check("latest two exempt",History.Old(sorted).First()==sorted[2]);
            var dup = new Evidence { PathName=manifest,Bytes=a.Bytes,Proof=new string('0',72)+a.Proof.Substring(72) };
            check("same path not duplicate",!Inventory.Matches(a,a));
            check("independent matching contents",Inventory.Matches(a,dup));
            check("different contents",!Inventory.Matches(a,b));
            bool cancelled=false;
            try { Inventory.Scan(root,new string[0],new CancellationToken(true)); }
            catch (OperationCanceledException) { cancelled=true; }
            check("cancel before enumeration",cancelled);
            check("development directory protected",!GuardedFile.Package(root));
            check("no authority over test directory",!Evidence.Remove(root,b,token));
            check("preserve all originals",File.Exists(zip) && File.Exists(ticket) && File.Exists(manifest));
        }
    }
}
