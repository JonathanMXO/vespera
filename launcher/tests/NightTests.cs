// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Drawing;
using System.Windows.Forms;

namespace Larp
{
    static class NightTests
    {
        internal static void Check(Action<string,string,string> same)
        {
            same("log hidden before eight",LaunchProgress.OffersLog(7.99,true).ToString(),"False");
            same("no phantom log",LaunchProgress.OffersLog(8,false).ToString(),"False");
            same("log on demand",LaunchProgress.OffersLog(8,true).ToString(),"True");
            same("elapsed minutes",LaunchProgress.Clock(125),"02:05");
            same("panel settles",HomeView.EntranceOffset(210,14).ToString(),"0");
            same("start logical offset",HomeView.EntranceOffset(0,7).ToString(),"7");
            var normal = new Size(1100,665);
            var first = WaitLayout.For(normal,96);
            same("left alignment",first.Card.Left.ToString(),"80");
            same("bounded card",first.Card.Width.ToString(),"720");
            using (var wait = new LaunchProgress())
            {
                float old = Scaling.Dpi;
                try
                {
                    for (int n=0; n<5; n++)
                    foreach (var dpi in new[] {96,120,144,192,96})
                    foreach (Size area in new[] {normal,new Size(1920,1048),new Size(512,338),new Size(3840,1200),
                                                  Size.Empty,new Size(720,1200),normal})
                    {
                        Scaling.Select(dpi);
                        wait.Size = area;
                        wait.Advance(n*4);
                        wait.Reflow();
                        var q = WaitLayout.For(area,dpi);
                        same("one action",wait.Controls.Count.ToString(),"1");
                        same("same log geometry",wait.Controls["WaitLog"].Bounds.ToString(),q.Log.ToString());
                        if (area.IsEmpty) continue;
                        var city = Night.Cover(new Size(1920,1080),area);
                        same("covers",city.Contains(new Rectangle(Point.Empty,area)).ToString(),"True");
                        same("one card",new Rectangle(Point.Empty,area).Contains(q.Card).ToString(),"True");
                        same("log stays inside",q.Card.Contains(q.Log).ToString(),"True");
                        same("distinct regions",(q.Brand.Bottom<=q.Card.Top && q.Rail.Bottom<=q.Log.Top &&
                            q.Log.Right<=q.Time.Left && q.Card.Contains(q.Time)).ToString(),"True");
                    }
                }
                finally { Scaling.Select(old); }
            }
            same("cycle returns to original layout",WaitLayout.For(normal,96).Card.ToString(),first.Card.ToString());
        }
    }
}
