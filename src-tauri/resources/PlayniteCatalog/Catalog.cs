using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Globalization;
using System.Text;
using System.Web.Script.Serialization;
using System.Windows.Forms;
using LiteDB;

// Read only catalog metadata belonging to the original Playnite library integration.
internal static class Catalog {
    public class Snapshot { public Guid Id {get;set;} public bool IsManual {get;set;} public bool IsIgnored {get;set;} public bool IsDeleted {get;set;} public List<Item> Items {get;set;} }
    public class Item { public string Name {get;set;} public string Description {get;set;} public bool IsHidden {get;set;} public DateTime? DateUnlocked {get;set;} public string UrlLocked {get;set;} public string UrlUnlocked {get;set;} public float? Percent {get;set;} }
    [STAThread]
    static int Main(string[] args) {
        bool achievements = args.Length == 4 && (args[2] == "choose-achievements" || args[2] == "read-achievements");
        if (!achievements && args.Length != 3) return 2;
        Guid plugin;
        if (args[0] == "ea") plugin = new Guid("85DD7072-2F20-4E76-A007-41035E390724");
        else if (achievements && args[0] == "battlenet" && args[3].Equals("wow", StringComparison.OrdinalIgnoreCase)) plugin = new Guid("E3C26A3D-D695-4CB7-A769-5FF7612C7EDD");
        else if (!achievements && args[0] == "ubisoft") plugin = new Guid("C2F038E5-8B92-4877-91F1-DA9094155FC5");
        else return 2;
        try {
            var path = args[1];
            if (args[2] == "choose-achievements" || (!File.Exists(path) && args[2] == "choose")) {
                using (var picker = new OpenFileDialog {Title = "Playnite · games.db", Filter = "Playnite (games.db)|games.db"}) {
                    if (File.Exists(path)) picker.InitialDirectory = Path.GetDirectoryName(path);
                    if (picker.ShowDialog() != DialogResult.OK) return 3;
                    path = picker.FileName;
                }
            }
            if (!File.Exists(path) || !Path.GetFileName(path).Equals("games.db", StringComparison.OrdinalIgnoreCase)) return 4;
            var items = new List<object>();
            Guid? match = null;
            using (var db = new LiteDatabase(new ConnectionString {Filename = path, Mode = LiteDB.FileMode.ReadOnly})) {
                if (!db.CollectionExists("Game")) return 4;
                foreach (var game in db.GetCollection("Game").FindAll()) {
                    if (!game["PluginId"].IsGuid || game["PluginId"].AsGuid != plugin) continue;
                    if (!game["GameId"].IsString || !game["Name"].IsString) continue;
                    if (achievements) {
                        var comparison = args[0] == "battlenet" ? StringComparison.OrdinalIgnoreCase : StringComparison.Ordinal;
                        if (!String.Equals(game["GameId"].AsString,args[3],comparison)) continue;
                        if (match.HasValue || !game["_id"].IsGuid) return 6;
                        match = game["_id"].AsGuid;
                        continue;
                    }
                    items.Add(new { id = game["GameId"].AsString, name = game["Name"].AsString });
                }
            }
            if (achievements) {
                if (!match.HasValue) return 6;
                var parent = Directory.GetParent(path);
                if (parent == null || parent.Parent == null) return 7;
                var file = Path.Combine(parent.Parent.FullName,"ExtensionsData","cebe6d32-8c46-4459-b993-5a5189d60788","SuccessStory",match.Value.ToString("D") + ".json");
                var info = new FileInfo(file);
                if (!info.Exists || info.Length > 16000000) return 7;
                var data = new JavaScriptSerializer {MaxJsonLength=16000000}.Deserialize<Snapshot>(File.ReadAllText(file));
                if (data == null || data.Id != match || data.IsManual || data.IsIgnored || data.IsDeleted || data.Items == null || data.Items.Count == 0) return 7;
                foreach (var a in data.Items) {
                    if (a == null || String.IsNullOrWhiteSpace(a.Name)) continue;
                    bool unlocked = a.DateUnlocked.HasValue && a.DateUnlocked.Value.Year > 1;
                    var secret = a.IsHidden && !unlocked;
                    var img = unlocked ? a.UrlUnlocked : a.UrlLocked;
                    Uri url;
                    var icon = !secret && Uri.TryCreate(img,UriKind.Absolute,out url) && url.Scheme == "https" && url.UserInfo == "" ? url.AbsoluteUri : null;
                    items.Add(new {name=secret?"":a.Name, description=secret?"":a.Description??"", icon, unlocked,
                        unlockedAt=unlocked?(long?)(a.DateUnlocked.Value.ToUniversalTime()-new DateTime(1970,1,1,0,0,0,DateTimeKind.Utc)).TotalSeconds:null,
                        rarity=a.Percent>=0 && a.Percent<=100 ? a.Percent:null, gamerscore=(int?)null, secret});
                }
                if(items.Count==0)return 7;
            }
            Console.OutputEncoding = new UTF8Encoding(false);
            Console.Write(new JavaScriptSerializer {MaxJsonLength = 16000000}.Serialize(new {path, items}));
            return 0;
        } catch (Exception) { return 5; }
    }

}
