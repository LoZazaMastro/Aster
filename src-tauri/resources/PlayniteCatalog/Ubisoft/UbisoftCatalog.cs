using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Web.Script.Serialization;
using ProtoBuf;
using YamlDotNet.RepresentationModel;

[ProtoContract] sealed class Collection { [ProtoMember(1)] public List<Product> Games {get;set;} }
[ProtoContract] sealed class Product {
    [ProtoMember(1)] public uint Id {get;set;}
    [ProtoMember(3)] public string Description {get;set;}
}
static class UbisoftCatalog {
    static YamlNode Field(YamlNode node,string name) {
        var mapping=node as YamlMappingNode;
        YamlNode value;
        return mapping!=null && mapping.Children.TryGetValue(new YamlScalarNode(name),out value)?value:null;
    }
    static string Scalar(YamlNode node) { var value=node as YamlScalarNode; return value==null?null:value.Value; }
    static int Main() {
        try {
            string dir=Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                "Ubisoft Game Launcher","cache","configuration");
            string modern=Path.Combine(dir,"configurations.vdat"),legacy=Path.Combine(dir,"configurations");
            Collection data;
            if(File.Exists(modern)){
                // The original Playnite 2.11 decoder works solely on the product metadata cache.
                var plugin=Assembly.LoadFrom(Path.Combine(AppDomain.CurrentDomain.BaseDirectory,"UplayLibrary.dll"));
                var decoder=plugin.GetType("UplayLibrary.Uplay",true).GetMethod("DecodeProductVdatCache",
                    BindingFlags.Public|BindingFlags.NonPublic|BindingFlags.Static);
                byte[] bytes=(byte[])decoder.Invoke(null,new object[]{modern});
                using(var stream=new MemoryStream(bytes,false)) data=Serializer.Deserialize<Collection>(stream);
            } else if(File.Exists(legacy)){
                using(var stream=File.OpenRead(legacy))data=Serializer.Deserialize<Collection>(stream);
            } else return 4;
            if(data.Games==null || data.Games.Count==0)return 4;
            var excluded=new HashSet<uint>();
            var titles=new Dictionary<uint,string>();
            foreach(var product in data.Games){
                if(product.Id==0 || String.IsNullOrWhiteSpace(product.Description))continue;
                var yaml=new YamlStream(); yaml.Load(new StringReader(product.Description));
                if(yaml.Documents.Count!=1)continue;
                var doc=yaml.Documents[0].RootNode;var root=Field(doc,"root");
                var addons=Field(root,"addons") as YamlSequenceNode;
                if(addons!=null)foreach(var entry in addons.Children){uint id;if(UInt32.TryParse(Scalar(Field(entry,"id")),out id))excluded.Add(id);}
                if(String.Equals(Scalar(Field(root,"is_ulc")),"true",StringComparison.OrdinalIgnoreCase)){excluded.Add(product.Id);continue;}
                if(Field(root,"start_game")==null || Field(root,"third_party_platform")!=null)continue;
                string name=Scalar(Field(root,"name"));
                if(String.IsNullOrWhiteSpace(name))continue;
                var translated=Scalar(Field(Field(Field(doc,"localizations"),"default"),name));
                titles[product.Id]=String.IsNullOrWhiteSpace(translated)?name:translated;
            }
            var items=titles.Where(x=>!excluded.Contains(x.Key)).Select(x=>new {id=x.Key.ToString(),name=x.Value}).ToArray();
            Console.OutputEncoding=new UTF8Encoding(false);
            Console.Write(new JavaScriptSerializer{MaxJsonLength=16000000}.Serialize(items));
            return 0;
        }catch(Exception){return 5;}
    }
}
