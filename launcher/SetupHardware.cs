// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.IO;
using System.Drawing;
using System.Windows.Forms;

namespace Larp
{
    // Snapshot for first run. Keep the same thresholds as the package checks.
    sealed class SetupHardware : Control
    {
        readonly double ram = Machine.RamGB(), commit = Machine.CommitLimitGB(), vram, drive, local, target;
        readonly string model, system, here;
        readonly string[] captions, values;
        readonly bool separate;
        public int DesignHeight { get { return separate ? 251 : 222; } }
        static int S(int n) { return Theme.S(n); }
        static string GB(double n) { return n > 0 ? n.ToString("0.#")+" GB" : "—"; }
        public static bool LowCommit(double gb) { return gb > 0 && gb+0.5 < Machine.CommitNeeded; }
        public static int Shortfall(double free,double required) { return free<0 ? 0 : (int)Math.Ceiling(Math.Max(0,required-free)); }

        public SetupHardware(string gpu,double memory,double driverCache)
        {
            model=gpu ?? L.T("GPU sin detectar");
            vram=memory;
            target=driverCache;
            // The drive the driver's shader cache is really on (a junction may move it off C:).
            system=Path.GetPathRoot(Machine.DriverCacheFolder(gpu));
            here=Path.GetPathRoot(Path.GetFullPath(Application.ExecutablePath));
            drive=Machine.FreeGB(system);
            separate=!string.Equals(here,system,StringComparison.OrdinalIgnoreCase);
            local=separate ? Machine.FreeGB(here) : -1;
            DoubleBuffered=true;
            TabStop=false;
            SetStyle(ControlStyles.ResizeRedraw,true);
            captions=new[] { "VRAM","RAM",L.T("Hilos del CPU") };
            values=new[] { GB(vram),GB(ram),Environment.ProcessorCount.ToString() };
            AccessibleRole=AccessibleRole.StaticText;
            AccessibleName=model+". VRAM "+values[0]+". RAM "+values[1]+". "+captions[2]+" "+values[2]+
                ". "+L.T("RAM y paginación")+" "+GB(commit)+". "+CommitHint()+". "+L.T("Espacio libre")+" "+GB(drive)+". "+DiskHint();
        }

        string CommitHint()
        {
            if(commit<=0)return L.T("Sin datos del sistema");
            if(!LowCommit(commit))return L.T("Capacidad suficiente para iniciar");
            return ram>0 ? L.F("Paginación sugerida en SSD · {0:0} GB o más",Math.Ceiling(Machine.CommitNeeded-ram))
                         : L.F("Objetivo total · {0:0} GB",Machine.CommitNeeded);
        }
        string DiskHint()
        {
            if(drive<0)return L.T("Sin datos del sistema");
            int need=Shortfall(drive,target);
            return need>0 ? L.F("Libera {0} GB para la caché del controlador.",need)
                : L.F("La caché del controlador puede usar {0} GB.",target);
        }

        void Draw(Graphics g,string s,Font font,Color ink,int x,int y,int w,int h,bool right)
        {
            TextRenderer.DrawText(g,s,font,new Rectangle(x,S(y),Math.Max(1,w),S(h)),ink,
                TextFormatFlags.NoPadding | TextFormatFlags.NoPrefix | TextFormatFlags.VerticalCenter |
                TextFormatFlags.SingleLine | TextFormatFlags.EndEllipsis | (right ? TextFormatFlags.Right : TextFormatFlags.Left));
        }

        void Meter(Graphics g,int y,string title,string hint,double value,double goal,bool warn)
        {
            Color accent=value<0 ? Theme.Dim : warn ? Theme.Caution : Theme.Good;
            Draw(g,title,Theme.Body,Theme.Text,0,y,Width-S(113),20,false);
            string measure=value<0 ? "—" : value.ToString("0.#")+" / "+goal.ToString("0")+" GB";
            Draw(g,measure,Theme.Strong,accent,0,y,Width,20,true);
            int bar=S(y+24);
            using (var ink=new SolidBrush(Theme.Border)) g.FillRectangle(ink,0,bar,Width,S(3));
            if (goal>0 && value>=0) using (var ink=new SolidBrush(accent))
                g.FillRectangle(ink,0,bar,(int)(Width*Math.Min(1,value/goal)),S(3));
            Draw(g,hint,Theme.Small,warn ? Theme.Caution : Theme.Dim,0,y+31,Width,19,false);
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g=e.Graphics;
            g.Clear(Theme.Surface);
            Color aqua=SystemInformation.HighContrast ? Theme.Text : Color.FromArgb(119,225,219);
            Draw(g,model,Theme.Strong,Theme.Text,0,0,Width,25,false);
            int unit=(Width+S(5))/3;
            for (int i=0;i<3;i++)
            {
                int x=i*unit;
                Theme.FillRound(g,new Rectangle(x,S(30),Math.Max(1,unit-S(5)),S(55)),S(7),Theme.Panel,Theme.Border);
                Draw(g,values[i],Theme.Strong,Theme.Text,x+S(9),34,unit-S(15),24,false);
                Draw(g,captions[i],Theme.Small,aqua,x+S(9),58,unit-S(15),20,false);
            }
            Meter(g,97,L.T("RAM y paginación"),CommitHint(),commit>0 ? commit : -1,Machine.CommitNeeded,LowCommit(commit));
            Meter(g,159,L.T("Espacio libre")+"  "+system.TrimEnd('\\'),DiskHint(),drive,target,Shortfall(drive,target)>0);
            if (separate) Draw(g,L.T("Espacio libre")+"  "+here.TrimEnd('\\')+"    "+(local<0 ? "—" : local.ToString("0.#")+" GB"),
                Theme.Help,Theme.Dim,0,219,Width,25,false);
        }
    }
}
