
export const newsSourceCatalog: Record<string, { name: string; url: string; tags: string[] }[]> = {
  IT: [
    {"name":"ANSA","url":"https://www.ansa.it/sito/notizie/topnews/topnews_rss.xml","tags":["politics","all"]},
    {"name":"Il Post","url":"https://www.ilpost.it/feed/","tags":["politics","culture","all"]},
    {"name":"RaiNews","url":"https://news.google.com/rss/search?q=site%3Arainews.it&hl=it-IT&gl=IT&ceid=IT%3Ait","tags":["politics","all"]},
    {"name":"Sky TG24","url":"https://news.google.com/rss/search?q=site%3Atg24.sky.it&hl=it-IT&gl=IT&ceid=IT%3Ait","tags":["politics","all"]},
    {"name":"la Repubblica","url":"https://news.google.com/rss/search?q=site%3Arepubblica.it&hl=it-IT&gl=IT&ceid=IT%3Ait","tags":["politics","culture","all"]},
    {"name":"Il Sole 24 Ore","url":"https://news.google.com/rss/search?q=site%3Ailsole24ore.com&hl=it-IT&gl=IT&ceid=IT%3Ait","tags":["politics","tech","all"]},
    {"name":"DDay.it","url":"https://news.google.com/rss/search?q=site%3Adday.it&hl=it-IT&gl=IT&ceid=IT%3Ait","tags":["tech"]},
    {"name":"Tom's Hardware Italia","url":"https://www.tomshw.it/feed/no-offerte","tags":["tech","games","all"]},
    {"name":"Multiplayer.it","url":"https://multiplayer.it/feed/rss/homepage/","tags":["games"]},
    {"name":"SpazioGames","url":"https://www.spaziogames.it/feed","tags":["games","all"]},
    {"name":"Everyeye.it","url":"https://news.google.com/rss/search?q=site%3Aeveryeye.it&hl=it-IT&gl=IT&ceid=IT%3Ait","tags":["games","cinema","comics"]},
    {"name":"IGN Italia","url":"https://it.ign.com/feed.xml","tags":["games","cinema"]},
    {"name":"BadTaste","url":"https://www.badtaste.it/feed","tags":["cinema","comics","culture","all"]},
    {"name":"Rolling Stone Italia","url":"https://www.rollingstone.it/feed/","tags":["music","cinema","culture"]},
    {"name":"Rockol","url":"https://news.google.com/rss/search?q=site%3Arockol.it&hl=it-IT&gl=IT&ceid=IT%3Ait","tags":["music"]},
    {"name":"ComingSoon.it","url":"https://news.google.com/rss/search?q=site%3Acomingsoon.it&hl=it-IT&gl=IT&ceid=IT%3Ait","tags":["cinema"]},
    {"name":"MYmovies","url":"https://news.google.com/rss/search?q=site%3Amymovies.it&hl=it-IT&gl=IT&ceid=IT%3Ait","tags":["cinema"]},
    {"name":"Artribune","url":"https://www.artribune.com/feed/","tags":["art","culture"]},
    {"name":"Dissapore","url":"https://www.dissapore.com/feed/","tags":["food"]},
    {"name":"Lonely Planet Italia","url":"https://news.google.com/rss/search?q=site%3Alonelyplanetitalia.it&hl=it-IT&gl=IT&ceid=IT%3Ait","tags":["travel"]},
    {"name":"Corriere dello Sport","url":"https://www.corrieredellosport.it/rss/home","tags":["sports"]},
    {"name":"Open","url":"https://www.open.online/feed/","tags":["all"]},
    {"name":"Fanpage","url":"https://www.fanpage.it/feed/","tags":["all"]}
  ],
  US: [
    {"name":"NPR","url":"https://news.google.com/rss/search?q=site%3Anpr.org&hl=en-US&gl=US&ceid=US%3Aen","tags":["politics","music","culture","all"]},
    {"name":"CBS News","url":"https://www.cbsnews.com/latest/rss/main","tags":["politics","all"]},
    {"name":"NBC News","url":"https://feeds.nbcnews.com/nbcnews/public/news","tags":["politics","all"]},
    {"name":"PBS News","url":"https://www.pbs.org/newshour/feeds/rss/headlines","tags":["politics","all"]},
    {"name":"The Verge","url":"https://www.theverge.com/rss/index.xml","tags":["tech","games"]},
    {"name":"Ars Technica","url":"https://feeds.arstechnica.com/arstechnica/index","tags":["tech"]},
    {"name":"IGN","url":"https://feeds.feedburner.com/ign/all","tags":["games","cinema"]},
    {"name":"Pitchfork","url":"https://pitchfork.com/rss/news/","tags":["music"]},
    {"name":"Variety","url":"https://variety.com/feed/","tags":["cinema"]},
    {"name":"The Comics Journal","url":"https://www.tcj.com/feed/","tags":["comics"]},
    {"name":"ARTnews","url":"https://www.artnews.com/feed/","tags":["art"]},
    {"name":"Eater","url":"https://www.eater.com/rss/index.xml","tags":["food"]},
    {"name":"Lonely Planet","url":"https://news.google.com/rss/search?q=site%3Alonelyplanet.com&hl=en-US&gl=US&ceid=US%3Aen","tags":["travel"]}
  ],
  FR: [
    {"name":"Le Monde","url":"https://www.lemonde.fr/rss/une.xml","tags":["politics","all"]},
    {"name":"Franceinfo","url":"https://www.francetvinfo.fr/titres.rss","tags":["politics","all"]},
    {"name":"20 Minutes","url":"https://www.20minutes.fr/feeds/rss-une.xml","tags":["politics","all"]},
    {"name":"Numerama","url":"https://www.numerama.com/feed/","tags":["tech","games"]},
    {"name":"Les Inrockuptibles","url":"https://news.google.com/rss/search?q=site%3Alesinrocks.com&hl=fr-FR&gl=FR&ceid=FR%3Afr","tags":["music","cinema","culture"]}
  ],
  DE: [
    {"name":"Tagesschau","url":"https://www.tagesschau.de/index~rss2.xml","tags":["politics","all"]},
    {"name":"Der Spiegel","url":"https://www.spiegel.de/schlagzeilen/index.rss","tags":["politics","all"]},
    {"name":"FAZ","url":"https://www.faz.net/rss/aktuell/","tags":["politics","all"]},
    {"name":"Heise","url":"https://www.heise.de/rss/heise-atom.xml","tags":["tech"]}
  ],
  ES: [
    {"name":"El País","url":"https://feeds.elpais.com/mrss-s/pages/ep/site/elpais.com/portada","tags":["politics","all"]},
    {"name":"RTVE Noticias","url":"https://api2.rtve.es/rss/temas_noticias.xml","tags":["politics","all"]},
    {"name":"20minutos","url":"https://www.20minutos.es/rss/","tags":["politics","all"]},
    {"name":"Xataka","url":"https://www.xataka.com/index.xml","tags":["tech"]},
    {"name":"3DJuegos","url":"https://www.3djuegos.com/index.xml","tags":["games"]}
  ],
  AR: [
    {"name":"Clarín","url":"https://news.google.com/rss/search?q=site%3Aclarin.com%20when%3A7d&hl=es-419&gl=AR&ceid=AR%3Aes-419","tags":["politics","all"]},
    {"name":"Infobae","url":"https://news.google.com/rss/search?q=site%3Ainfobae.com%20when%3A7d&hl=es-419&gl=AR&ceid=AR%3Aes-419","tags":["politics","all"]},
    {"name":"La Nación","url":"https://news.google.com/rss/search?q=site%3Alanacion.com.ar%20when%3A7d&hl=es-419&gl=MX&ceid=MX%3Aes-419","tags":["politics","all"]},
    {"name":"TN","url":"https://news.google.com/rss/search?q=site%3Atn.com.ar%20when%3A7d&hl=es-419&gl=AR&ceid=AR%3Aes-419","tags":["politics","all"]},
    {"name":"Olé","url":"https://news.google.com/rss/search?q=site%3Aole.com.ar%20when%3A7d&hl=es-419&gl=AR&ceid=AR%3Aes-419","tags":["sports"]}
  ],
  BG: [
    {"name":"Mediapool","url":"https://news.google.com/rss/search?q=site%3Amediapool.bg%20when%3A7d&hl=bg&gl=BG&ceid=BG%3Abg","tags":["politics","all"]},
    {"name":"БНР","url":"https://news.google.com/rss/search?q=site%3Abnr.bg%20when%3A7d&hl=bg&gl=BG&ceid=BG%3Abg","tags":["politics","culture","all"]},
    {"name":"БНТ Новини","url":"https://news.google.com/rss/search?q=site%3Abntnews.bg%20when%3A7d&hl=bg&gl=BG&ceid=BG%3Abg","tags":["politics","all"]},
    {"name":"Площад Славейков","url":"https://news.google.com/rss/search?q=site%3Aploshtadslaveikov.com%20when%3A7d&hl=bg&gl=BG&ceid=BG%3Abg","tags":["culture"]}
  ],
  BO: [
    {"name":"El Deber","url":"https://news.google.com/rss/search?q=site%3Aeldeber.com.bo%20when%3A7d&hl=es-419&gl=MX&ceid=MX%3Aes-419","tags":["politics","all"]},
    {"name":"Los Tiempos","url":"https://news.google.com/rss/search?q=site%3Alostiempos.com%20when%3A7d&hl=es-419&gl=BO&ceid=BO%3Aes-419","tags":["politics","all"]},
    {"name":"Opinión","url":"https://www.opinion.com.bo/rss/","tags":["politics","all"]},
    {"name":"Unitel","url":"https://news.google.com/rss/search?q=site%3Aunitel.bo%20when%3A7d&hl=es-419&gl=BO&ceid=BO%3Aes-419","tags":["politics","all"]}
  ],
  BR: [
    {"name":"Agência Brasil","url":"https://news.google.com/rss/search?q=site%3Aagenciabrasil.ebc.com.br%20when%3A7d&hl=pt-BR&gl=BR&ceid=BR%3Apt-BR","tags":["politics","culture","all"]},
    {"name":"Folha de S.Paulo","url":"https://news.google.com/rss/search?q=site%3Afolha.uol.com.br%20when%3A7d&hl=pt-BR&gl=BR&ceid=BR%3Apt-BR","tags":["politics","all"]},
    {"name":"g1","url":"https://g1.globo.com/rss/g1/","tags":["politics","all"]},
    {"name":"MeuPlayStation","url":"https://news.google.com/rss/search?q=site%3Ameups.com.br%20when%3A7d&hl=pt-BR&gl=BR&ceid=BR%3Apt-BR","tags":["games"]},
    {"name":"Omelete","url":"https://news.google.com/rss/search?q=site%3Aomelete.com.br%20when%3A7d&hl=pt-BR&gl=BR&ceid=BR%3Apt-BR","tags":["cinema","games","culture"]},
    {"name":"Tecnoblog","url":"https://news.google.com/rss/search?q=site%3Atecnoblog.net%20when%3A7d&hl=pt-BR&gl=BR&ceid=BR%3Apt-BR","tags":["tech"]}
  ],
  CL: [
    {"name":"BioBioChile","url":"https://news.google.com/rss/search?q=site%3Abiobiochile.cl%20when%3A7d&hl=es-419&gl=CL&ceid=CL%3Aes-419","tags":["politics","all"]},
    {"name":"Cooperativa","url":"https://news.google.com/rss/search?q=site%3Acooperativa.cl%20when%3A7d&hl=es-419&gl=CL&ceid=CL%3Aes-419","tags":["politics","all"]},
    {"name":"Emol","url":"https://news.google.com/rss/search?q=site%3Aemol.com%20when%3A7d&hl=es-419&gl=CL&ceid=CL%3Aes-419","tags":["politics","all"]},
    {"name":"La Tercera","url":"https://news.google.com/rss/search?q=site%3Alatercera.com%20when%3A7d&hl=es-419&gl=CL&ceid=CL%3Aes-419","tags":["politics","all"]},
    {"name":"RedGol","url":"https://news.google.com/rss/search?q=site%3Aredgol.cl%20when%3A7d&hl=es-419&gl=CL&ceid=CL%3Aes-419","tags":["sports"]}
  ],
  CN: [
    {"name":"BBC 中文","url":"https://feeds.bbci.co.uk/zhongwen/simp/rss.xml","tags":["politics","all"]},
    {"name":"DW 中文","url":"https://rss.dw.com/rdf/rss-chi-all","tags":["politics","all"]},
    {"name":"澎湃新闻","url":"https://news.google.com/rss/search?q=site%3Athepaper.cn%20when%3A7d&hl=zh-CN&gl=CN&ceid=CN%3Azh-Hans","tags":["politics","all"]},
    {"name":"央视新闻","url":"https://news.google.com/rss/search?q=site%3Anews.cctv.com%20when%3A7d&hl=zh-CN&gl=CN&ceid=CN%3Azh-Hans","tags":["politics","all"]},
    {"name":"联合早报 中国","url":"https://news.google.com/rss/search?q=site%3Azaobao.com.sg%20when%3A7d&hl=zh-CN&gl=CN&ceid=CN%3Azh-Hans","tags":["politics","all"]},
    {"name":"IT之家","url":"https://www.ithome.com/rss/","tags":["tech"]},
    {"name":"新浪体育","url":"https://news.google.com/rss/search?q=site%3Asports.sina.com.cn%20when%3A7d&hl=zh-CN&gl=CN&ceid=CN%3Azh-CN","tags":["sports"]}
  ],
  CO: [
    {"name":"Caracol Radio","url":"https://news.google.com/rss/search?q=site%3Acaracol.com.co%20when%3A7d&hl=es-419&gl=CO&ceid=CO%3Aes-419","tags":["politics","all"]},
    {"name":"El Espectador","url":"https://news.google.com/rss/search?q=site%3Aelespectador.com%20when%3A7d&hl=es-419&gl=CO&ceid=CO%3Aes-419","tags":["politics","all"]},
    {"name":"El Tiempo","url":"https://news.google.com/rss/search?q=site%3Aeltiempo.com%20when%3A7d&hl=es-419&gl=CO&ceid=CO%3Aes-419","tags":["politics","all"]},
    {"name":"Semana","url":"https://news.google.com/rss/search?q=site%3Asemana.com%20when%3A7d&hl=es-419&gl=CO&ceid=CO%3Aes-419","tags":["politics","all"]},
    {"name":"Futbolred","url":"https://news.google.com/rss/search?q=site%3Afutbolred.com%20when%3A7d&hl=es-419&gl=CO&ceid=CO%3Aes-419","tags":["sports"]}
  ],
  CR: [
    {"name":"CRHoy","url":"https://news.google.com/rss/search?q=site%3Acrhoy.com%20when%3A7d&hl=es-419&gl=CR&ceid=CR%3Aes-419","tags":["politics","all"]},
    {"name":"La Nación","url":"https://news.google.com/rss/search?q=site%3Anacion.com%20when%3A7d&hl=es-419&gl=CR&ceid=CR%3Aes-419","tags":["politics","all"]},
    {"name":"La República","url":"https://news.google.com/rss/search?q=site%3Alarepublica.net%20when%3A7d&hl=es-419&gl=CR&ceid=CR%3Aes-419","tags":["politics","all"]},
    {"name":"Teletica","url":"https://news.google.com/rss/search?q=site%3Ateletica.com%20when%3A7d&hl=es-419&gl=MX&ceid=MX%3Aes-419","tags":["politics","all"]}
  ],
  CU: [
    {"name":"14ymedio","url":"https://news.google.com/rss/search?q=site%3A14ymedio.com%20when%3A7d&hl=es-419&gl=CU&ceid=CU%3Aes-419","tags":["politics","all"]},
    {"name":"Cubadebate","url":"https://news.google.com/rss/search?q=site%3Acubadebate.cu%20when%3A7d&hl=es-419&gl=CU&ceid=CU%3Aes-419","tags":["politics","all"]},
    {"name":"Granma","url":"https://news.google.com/rss/search?q=site%3Agranma.cu%20when%3A7d&hl=es-419&gl=CU&ceid=CU%3Aes-419","tags":["politics","all"]}
  ],
  CZ: [
    {"name":"ČT24","url":"https://news.google.com/rss/search?q=site%3Act24.ceskatelevize.cz%20when%3A7d&hl=cs&gl=CZ&ceid=CZ%3Acs","tags":["politics","all"]},
    {"name":"iDNES.cz","url":"https://news.google.com/rss/search?q=site%3Awww.idnes.cz%20when%3A7d&hl=cs&gl=CZ&ceid=CZ%3Acs","tags":["politics","all"]},
    {"name":"Novinky.cz","url":"https://news.google.com/rss/search?q=site%3Awww.novinky.cz%20when%3A7d&hl=cs&gl=CZ&ceid=CZ%3Acs","tags":["politics","all"]},
    {"name":"Games.cz","url":"https://news.google.com/rss/search?q=site%3Agames.tiscali.cz%20when%3A7d&hl=cs&gl=CZ&ceid=CZ%3Acs","tags":["games"]},
    {"name":"Sport.cz","url":"https://news.google.com/rss/search?q=site%3Awww.sport.cz%20when%3A7d&hl=cs&gl=CZ&ceid=CZ%3Acs","tags":["sports"]}
  ],
  DK: [
    {"name":"Berlingske","url":"https://news.google.com/rss/search?q=site%3Aberlingske.dk%20when%3A7d&hl=da&gl=DK&ceid=DK%3Ada","tags":["politics","all"]},
    {"name":"DR Nyheder","url":"https://news.google.com/rss/search?q=site%3Adr.dk%20when%3A7d&hl=da&gl=DK&ceid=DK%3Ada","tags":["politics","all"]},
    {"name":"Ekstra Bladet","url":"https://ekstrabladet.dk/rssfeed/all/","tags":["politics","all"]},
    {"name":"TV 2","url":"https://news.google.com/rss/search?q=site%3Atv2.dk%20when%3A7d&hl=da&gl=DK&ceid=DK%3Ada","tags":["politics","all"]}
  ],
  DO: [
    {"name":"Diario Libre","url":"https://news.google.com/rss/search?q=site%3Adiariolibre.com%20when%3A7d&hl=es-419&gl=DO&ceid=DO%3Aes-419","tags":["politics","all"]},
    {"name":"Hoy","url":"https://news.google.com/rss/search?q=site%3Ahoy.com.do%20when%3A7d&hl=es-419&gl=DO&ceid=DO%3Aes-419","tags":["politics","all"]},
    {"name":"Listín Diario","url":"https://news.google.com/rss/search?q=site%3Alistindiario.com%20when%3A7d&hl=es-419&gl=DO&ceid=DO%3Aes-419","tags":["politics","all"]},
    {"name":"Noticias SIN","url":"https://news.google.com/rss/search?q=site%3Anoticiassin.com%20when%3A7d&hl=es-419&gl=DO&ceid=DO%3Aes-419","tags":["politics","all"]}
  ],
  EC: [
    {"name":"El Comercio","url":"https://news.google.com/rss/search?q=site%3Aelcomercio.com%20when%3A7d&hl=es-419&gl=MX&ceid=MX%3Aes-419","tags":["politics","all"]},
    {"name":"El Universo","url":"https://news.google.com/rss/search?q=site%3Aeluniverso.com%20when%3A7d&hl=es-419&gl=EC&ceid=EC%3Aes-419","tags":["politics","all"]},
    {"name":"La Hora","url":"https://news.google.com/rss/search?q=site%3Alahora.com.ec%20when%3A7d&hl=es-419&gl=EC&ceid=EC%3Aes-419","tags":["politics","all"]},
    {"name":"Primicias","url":"https://news.google.com/rss/search?q=site%3Aprimicias.ec%20when%3A7d&hl=es-419&gl=EC&ceid=EC%3Aes-419","tags":["politics","all"]}
  ],
  FI: [
    {"name":"MTV Uutiset","url":"https://news.google.com/rss/search?q=site%3Amtvuutiset.fi%20when%3A7d&hl=fi&gl=FI&ceid=FI%3Afi","tags":["politics","all"]},
    {"name":"Helsingin Sanomat","url":"https://news.google.com/rss/search?q=site%3Ahs.fi%20when%3A7d&hl=fi&gl=FI&ceid=FI%3Afi","tags":["politics","all"]},
    {"name":"Ilta-Sanomat","url":"https://news.google.com/rss/search?q=site%3Ais.fi%20when%3A7d&hl=fi&gl=FI&ceid=FI%3Afi","tags":["politics","all"]},
    {"name":"Yle Uutiset","url":"https://yle.fi/rss/uutiset/tuoreimmat","tags":["politics","all"]},
    {"name":"Episodi","url":"https://news.google.com/rss/search?q=site%3Aepisodi.fi%20when%3A7d&hl=fi&gl=FI&ceid=FI%3Afi","tags":["cinema"]},
    {"name":"Pelaaja","url":"https://news.google.com/rss/search?q=site%3Apelaaja.fi%20when%3A7d&hl=fi&gl=FI&ceid=FI%3Afi","tags":["games"]}
  ],
  GR: [
    {"name":"ERT News","url":"https://news.google.com/rss/search?q=site%3Aertnews.gr%20when%3A7d&hl=el&gl=GR&ceid=GR%3Ael","tags":["politics","culture","all"]},
    {"name":"in.gr","url":"https://news.google.com/rss/search?q=site%3Ain.gr%20when%3A7d&hl=el&gl=GR&ceid=GR%3Ael","tags":["politics","all"]},
    {"name":"Η Καθημερινή","url":"https://news.google.com/rss/search?q=site%3Akathimerini.gr%20when%3A7d&hl=el&gl=GR&ceid=GR%3Ael","tags":["politics","culture","all"]},
    {"name":"FLIX","url":"https://news.google.com/rss/search?q=site%3Aflix.gr%20when%3A7d&hl=el&gl=GR&ceid=GR%3Ael","tags":["cinema"]},
    {"name":"Techblog","url":"https://news.google.com/rss/search?q=site%3Atechblog.gr%20when%3A7d&hl=el&gl=GR&ceid=GR%3Ael","tags":["tech"]},
    {"name":"Unboxholics","url":"https://news.google.com/rss/search?q=site%3Aunboxholics.com%20when%3A7d&hl=el&gl=GR&ceid=GR%3Ael","tags":["games","tech","cinema"]}
  ],
  GT: [
    {"name":"Emisoras Unidas","url":"https://news.google.com/rss/search?q=site%3Aemisorasunidas.com%20when%3A7d&hl=es-419&gl=GT&ceid=GT%3Aes-419","tags":["politics","all"]},
    {"name":"La Hora","url":"https://news.google.com/rss/search?q=site%3Alahora.gt%20when%3A7d&hl=es-419&gl=GT&ceid=GT%3Aes-419","tags":["politics","all"]},
    {"name":"Prensa Libre","url":"https://news.google.com/rss/search?q=site%3Aprensalibre.com%20when%3A7d&hl=es-419&gl=GT&ceid=GT%3Aes-419","tags":["politics","all"]},
    {"name":"Soy502","url":"https://news.google.com/rss/search?q=site%3Asoy502.com%20when%3A7d&hl=es-419&gl=GT&ceid=GT%3Aes-419","tags":["politics","all"]}
  ],
  HN: [
    {"name":"El Heraldo","url":"https://news.google.com/rss/search?q=site%3Aelheraldo.hn%20when%3A7d&hl=es-419&gl=HN&ceid=HN%3Aes-419","tags":["politics","all"]},
    {"name":"La Prensa","url":"https://news.google.com/rss/search?q=site%3Alaprensa.hn%20when%3A7d&hl=es-419&gl=HN&ceid=HN%3Aes-419","tags":["politics","all"]}
  ],
  HU: [
    {"name":"HVG","url":"https://news.google.com/rss/search?q=site%3Ahvg.hu%20when%3A7d&hl=hu&gl=HU&ceid=HU%3Ahu","tags":["politics","culture","all"]},
    {"name":"Telex","url":"https://telex.hu/rss","tags":["politics","all"]},
    {"name":"Index","url":"https://index.hu/24ora/rss/","tags":["politics","all"]},
    {"name":"444","url":"https://444.hu/feed","tags":["politics","all"]},
    {"name":"GS Plus","url":"https://news.google.com/rss/search?q=site%3Agsplus.hu%20when%3A7d&hl=hu&gl=HU&ceid=HU%3Ahu","tags":["games","tech"]},
    {"name":"PORT.hu","url":"https://news.google.com/rss/search?q=site%3Aport.hu%20when%3A7d&hl=hu&gl=HU&ceid=HU%3Ahu","tags":["cinema","culture"]},
    {"name":"PROHARDVER!","url":"https://news.google.com/rss/search?q=site%3Aprohardver.hu%20when%3A7d&hl=hu&gl=HU&ceid=HU%3Ahu","tags":["tech"]}
  ],
  ID: [
    {"name":"ANTARA","url":"https://news.google.com/rss/search?q=site%3Awww.antaranews.com%20when%3A7d&hl=id&gl=ID&ceid=ID%3Aid","tags":["politics","all"]},
    {"name":"CNN Indonesia","url":"https://news.google.com/rss/search?q=site%3Awww.cnnindonesia.com%20when%3A7d&hl=id&gl=ID&ceid=ID%3Aid","tags":["politics","all"]},
    {"name":"detikcom","url":"https://news.google.com/rss/search?q=site%3Awww.detik.com%20when%3A7d&hl=id&gl=ID&ceid=ID%3Aid","tags":["politics","all"]},
    {"name":"Kompas","url":"https://news.google.com/rss/search?q=site%3Akompas.com%20when%3A7d&hl=id&gl=ID&ceid=ID%3Aid","tags":["politics","all"]},
    {"name":"Bola.net","url":"https://news.google.com/rss/search?q=site%3Awww.bola.net%20when%3A7d&hl=id&gl=ID&ceid=ID%3Aid","tags":["sports"]},
    {"name":"detikInet","url":"https://news.google.com/rss/search?q=site%3Ainet.detik.com%20when%3A7d&hl=id&gl=ID&ceid=ID%3Aid","tags":["tech"]},
    {"name":"Gamebrott","url":"https://news.google.com/rss/search?q=site%3Agamebrott.com%20when%3A7d&hl=id&gl=ID&ceid=ID%3Aid","tags":["games"]},
    {"name":"KapanLagi","url":"https://www.kapanlagi.com/feed/","tags":["music","cinema"]}
  ],
  KR: [
    {"name":"경향신문","url":"https://news.google.com/rss/search?q=site%3Awww.khan.co.kr%20when%3A7d&hl=ko&gl=KR&ceid=KR%3Ako","tags":["politics","all"]},
    {"name":"동아일보","url":"https://news.google.com/rss/search?q=site%3Awww.donga.com%20when%3A7d&hl=ko&gl=KR&ceid=KR%3Ako","tags":["politics","all"]},
    {"name":"연합뉴스","url":"https://www.yna.co.kr/rss/news.xml","tags":["politics","all"]},
    {"name":"조선일보","url":"https://www.chosun.com/arc/outboundfeeds/rss/?outputType=xml","tags":["politics","all"]},
    {"name":"한겨레","url":"https://www.hani.co.kr/rss/","tags":["politics","all"]},
    {"name":"KBS 뉴스","url":"https://news.google.com/rss/search?q=site%3Anews.kbs.co.kr%20when%3A7d&hl=ko&gl=KR&ceid=KR%3Ako","tags":["politics","all"]},
    {"name":"중앙일보","url":"https://news.google.com/rss/search?q=site%3Ajoongang.co.kr%20when%3A7d&hl=ko&gl=KR&ceid=KR%3Ako","tags":["politics","all"]},
    {"name":"게임메카","url":"https://news.google.com/rss/search?q=site%3Awww.gamemeca.com%20when%3A7d&hl=ko&gl=KR&ceid=KR%3Ako","tags":["games"]},
    {"name":"전자신문","url":"https://news.google.com/rss/search?q=site%3Awww.etnews.com%20when%3A7d&hl=ko&gl=KR&ceid=KR%3Ako","tags":["tech"]},
    {"name":"지디넷코리아","url":"https://news.google.com/rss/search?q=site%3Azdnet.co.kr%20when%3A7d&hl=ko&gl=KR&ceid=KR%3Ako","tags":["tech"]}
  ],
  MK: [
    {"name":"360 степени","url":"https://360stepeni.mk/feed/","tags":["politics","all"]},
    {"name":"МКД.МК","url":"https://mkd.mk/category/makedonija/feed/","tags":["politics","all"]},
    {"name":"Екипа","url":"https://ekipa.mk/feed/","tags":["sports"]},
    {"name":"GG.MK","url":"https://gg.mk/feed","tags":["games"]},
    {"name":"Екран","url":"https://ekran.mk/category/muzika/feed/","tags":["music"]},
    {"name":"Film+","url":"https://filmplus.mk/feed/","tags":["cinema"]},
    {"name":"Smartportal.mk","url":"https://smartportal.mk/feed/","tags":["tech"]},
    {"name":"Слободен печат","url":"https://www.slobodenpecat.mk/category/kultura/feed/","tags":["art","culture"]}
  ],
  MX: [
    {"name":"El Universal","url":"https://news.google.com/rss/search?q=site%3Aeluniversal.com.mx%20when%3A7d&hl=es-419&gl=MX&ceid=MX%3Aes-419","tags":["politics","all"]},
    {"name":"Milenio","url":"https://news.google.com/rss/search?q=site%3Amilenio.com%20when%3A7d&hl=es-419&gl=MX&ceid=MX%3Aes-419","tags":["politics","all"]},
    {"name":"Reforma","url":"https://news.google.com/rss/search?q=site%3Areforma.com%20when%3A7d&hl=es-419&gl=MX&ceid=MX%3Aes-419","tags":["politics","all"]},
    {"name":"Excélsior","url":"https://news.google.com/rss/search?q=site%3Aexcelsior.com.mx%20when%3A7d&hl=es-419&gl=MX&ceid=MX%3Aes-419","tags":["politics","all"]},
    {"name":"Récord","url":"https://news.google.com/rss/search?q=site%3Arecord.com.mx%20when%3A7d&hl=es-419&gl=MX&ceid=MX%3Aes-419","tags":["sports"]},
    {"name":"Xataka México","url":"https://news.google.com/rss/search?q=site%3Axataka.com.mx%20when%3A7d&hl=es-419&gl=MX&ceid=MX%3Aes-419","tags":["tech","games"]}
  ],
  NI: [
    {"name":"Confidencial","url":"https://news.google.com/rss/search?q=site%3Aconfidencial.digital%20when%3A7d&hl=es-419&gl=NI&ceid=NI%3Aes-419","tags":["politics","all"]},
    {"name":"La Prensa","url":"https://news.google.com/rss/search?q=site%3Alaprensani.com%20when%3A7d&hl=es-419&gl=NI&ceid=NI%3Aes-419","tags":["politics","all"]}
  ],
  NL: [
    {"name":"de Volkskrant","url":"https://www.volkskrant.nl/voorpagina/rss.xml","tags":["politics","culture","all"]},
    {"name":"NOS","url":"https://news.google.com/rss/search?q=site%3Anos.nl%20when%3A7d&hl=nl&gl=NL&ceid=NL%3Anl","tags":["politics","all"]},
    {"name":"NU.nl","url":"https://www.nu.nl/rss/Algemeen","tags":["politics","all"]}
  ],
  NO: [
    {"name":"Dagbladet","url":"https://news.google.com/rss/search?q=site%3Adagbladet.no%20when%3A7d&hl=no&gl=NO&ceid=NO%3Ano","tags":["politics","all"]},
    {"name":"VG","url":"https://news.google.com/rss/search?q=site%3Avg.no%20when%3A7d&hl=no&gl=NO&ceid=NO%3Ano","tags":["politics","all"]},
    {"name":"NRK","url":"https://www.nrk.no/nyheter/siste.rss","tags":["politics","all"]},
    {"name":"Gamereactor Norge","url":"https://news.google.com/rss/search?q=site%3Agamereactor.no%20when%3A7d&hl=no&gl=NO&ceid=NO%3Ano","tags":["games"]},
    {"name":"Montages","url":"https://news.google.com/rss/search?q=site%3Amontages.no%20when%3A7d&hl=no&gl=NO&ceid=NO%3Ano","tags":["cinema"]},
    {"name":"Tek.no","url":"https://news.google.com/rss/search?q=site%3Atek.no%20when%3A7d&hl=no&gl=NO&ceid=NO%3Ano","tags":["tech"]}
  ],
  PA: [
    {"name":"La Estrella de Panamá","url":"https://news.google.com/rss/search?q=site%3Alaestrella.com.pa%20when%3A7d&hl=es-419&gl=PA&ceid=PA%3Aes-419","tags":["politics","all"]},
    {"name":"La Prensa","url":"https://news.google.com/rss/search?q=site%3Aprensa.com%20when%3A7d&hl=es-419&gl=PA&ceid=PA%3Aes-419","tags":["politics","all"]},
    {"name":"Telemetro","url":"https://news.google.com/rss/search?q=site%3Atelemetro.com%20when%3A7d&hl=es-419&gl=PA&ceid=PA%3Aes-419","tags":["politics","all"]},
    {"name":"TVN Noticias","url":"https://news.google.com/rss/search?q=site%3Atvn-2.com%20when%3A7d&hl=es-419&gl=MX&ceid=MX%3Aes-419","tags":["politics","all"]}
  ],
  PE: [
    {"name":"El Comercio","url":"https://news.google.com/rss/search?q=site%3Aelcomercio.pe%20when%3A7d&hl=es-419&gl=PE&ceid=PE%3Aes-419","tags":["politics","all"]},
    {"name":"Gestión","url":"https://news.google.com/rss/search?q=site%3Agestion.pe%20when%3A7d&hl=es-419&gl=PE&ceid=PE%3Aes-419","tags":["politics","all"]},
    {"name":"La República","url":"https://news.google.com/rss/search?q=site%3Alarepublica.pe%20when%3A7d&hl=es-419&gl=PE&ceid=PE%3Aes-419","tags":["politics","all"]},
    {"name":"RPP","url":"https://news.google.com/rss/search?q=site%3Arpp.pe%20when%3A7d&hl=es-419&gl=PE&ceid=PE%3Aes-419","tags":["politics","all"]},
    {"name":"Depor","url":"https://news.google.com/rss/search?q=site%3Adepor.com%20when%3A7d&hl=es-419&gl=PE&ceid=PE%3Aes-419","tags":["sports"]}
  ],
  PL: [
    {"name":"Interia Wydarzenia","url":"https://news.google.com/rss/search?q=site%3Awydarzenia.interia.pl%20when%3A7d&hl=pl&gl=PL&ceid=PL%3Apl","tags":["politics","all"]},
    {"name":"Onet Wiadomości","url":"https://news.google.com/rss/search?q=site%3Awiadomosci.onet.pl%20when%3A7d&hl=pl&gl=PL&ceid=PL%3Apl","tags":["politics","all"]},
    {"name":"TVN24","url":"https://tvn24.pl/najnowsze.xml","tags":["politics","all"]},
    {"name":"Polsat News","url":"https://www.polsatnews.pl/rss/wszystkie.xml","tags":["politics","all"]},
    {"name":"RMF24","url":"https://www.rmf24.pl/feed","tags":["politics","all"]},
    {"name":"TVP Info","url":"https://news.google.com/rss/search?q=site%3Atvp.info%20when%3A7d&hl=pl&gl=PL&ceid=PL%3Apl","tags":["politics","all"]},
    {"name":"Dobreprogramy","url":"https://news.google.com/rss/search?q=site%3Awww.dobreprogramy.pl%20when%3A7d&hl=pl&gl=PL&ceid=PL%3Apl","tags":["tech"]},
    {"name":"Filmweb","url":"https://news.google.com/rss/search?q=site%3Awww.filmweb.pl%20when%3A7d&hl=pl&gl=PL&ceid=PL%3Apl","tags":["cinema"]},
    {"name":"GRYOnline.pl","url":"https://news.google.com/rss/search?q=site%3Awww.gry-online.pl%20when%3A7d&hl=pl&gl=PL&ceid=PL%3Apl","tags":["games"]},
    {"name":"PPE.pl","url":"https://news.google.com/rss/search?q=site%3Awww.ppe.pl%20when%3A7d&hl=pl&gl=PL&ceid=PL%3Apl","tags":["games"]},
    {"name":"Spider’s Web","url":"https://news.google.com/rss/search?q=site%3Aspidersweb.pl%20when%3A7d&hl=pl&gl=PL&ceid=PL%3Apl","tags":["tech"]},
    {"name":"Sport.pl","url":"https://news.google.com/rss/search?q=site%3Awww.sport.pl%20when%3A7d&hl=pl&gl=PL&ceid=PL%3Apl","tags":["sports"]}
  ],
  PR: [
    {"name":"El Nuevo Día","url":"https://news.google.com/rss/search?q=site%3Aelnuevodia.com%20when%3A7d&hl=es-419&gl=PR&ceid=PR%3Aes-419","tags":["politics","all"]},
    {"name":"El Vocero","url":"https://news.google.com/rss/search?q=site%3Aelvocero.com%20when%3A7d&hl=es-419&gl=PR&ceid=PR%3Aes-419","tags":["politics","all"]},
    {"name":"Metro Puerto Rico","url":"https://news.google.com/rss/search?q=site%3Ametro.pr%20when%3A7d&hl=es-419&gl=PR&ceid=PR%3Aes-419","tags":["politics","all"]},
    {"name":"Primera Hora","url":"https://news.google.com/rss/search?q=site%3Aprimerahora.com%20when%3A7d&hl=es-419&gl=PR&ceid=PR%3Aes-419","tags":["politics","all"]}
  ],
  PT: [
    {"name":"Diário de Notícias","url":"https://news.google.com/rss/search?q=site%3Adn.pt%20when%3A7d&hl=pt-PT&gl=PT&ceid=PT%3Apt-PT","tags":["politics","culture","all"]},
    {"name":"RTP Notícias","url":"https://news.google.com/rss/search?q=site%3Artp.pt%20when%3A7d&hl=pt-PT&gl=PT&ceid=PT%3Apt-PT","tags":["politics","all"]},
    {"name":"Echo Boomer","url":"https://news.google.com/rss/search?q=site%3Aechoboomer.pt%20when%3A7d&hl=pt-PT&gl=PT&ceid=PT%3Apt-PT","tags":["games","tech","cinema"]},
    {"name":"Pplware","url":"https://news.google.com/rss/search?q=site%3Applware.sapo.pt%20when%3A7d&hl=pt-PT&gl=PT&ceid=PT%3Apt-PT","tags":["tech"]}
  ],
  PY: [
    {"name":"ABC Color","url":"https://www.abc.com.py/arc/outboundfeeds/rss/?outputType=xml","tags":["politics","all"]},
    {"name":"Hoy","url":"https://news.google.com/rss/search?q=site%3Ahoy.com.py%20when%3A7d&hl=es-419&gl=PY&ceid=PY%3Aes-419","tags":["politics","all"]},
    {"name":"La Nación","url":"https://news.google.com/rss/search?q=site%3Alanacion.com.py%20when%3A7d&hl=es-419&gl=PY&ceid=PY%3Aes-419","tags":["politics","all"]},
    {"name":"Última Hora","url":"https://news.google.com/rss/search?q=site%3Aultimahora.com%20when%3A7d&hl=es-419&gl=PY&ceid=PY%3Aes-419","tags":["politics","all"]}
  ],
  RO: [
    {"name":"Digi24","url":"https://www.digi24.ro/rss","tags":["politics","all"]},
    {"name":"HotNews","url":"https://news.google.com/rss/search?q=site%3Ahotnews.ro%20when%3A7d&hl=ro&gl=RO&ceid=RO%3Aro","tags":["politics","all"]},
    {"name":"Adevărul","url":"https://adevarul.ro/rss/index","tags":["politics","all"]},
    {"name":"Go4it","url":"https://news.google.com/rss/search?q=site%3Awww.go4it.ro%20when%3A7d&hl=ro&gl=RO&ceid=RO%3Aro","tags":["tech"]},
    {"name":"ProSport","url":"https://news.google.com/rss/search?q=site%3Awww.prosport.ro%20when%3A7d&hl=ro&gl=RO&ceid=RO%3Aro","tags":["sports"]},
    {"name":"Zona IT","url":"https://news.google.com/rss/search?q=site%3Azonait.ro%20when%3A7d&hl=ro&gl=RO&ceid=RO%3Aro","tags":["tech"]}
  ],
  SE: [
    {"name":"Aftonbladet","url":"https://news.google.com/rss/search?q=site%3Aaftonbladet.se%20when%3A7d&hl=sv&gl=SE&ceid=SE%3Asv","tags":["politics","all"]},
    {"name":"Sveriges Radio","url":"https://news.google.com/rss/search?q=site%3Asverigesradio.se%20when%3A7d&hl=sv&gl=SE&ceid=SE%3Asv","tags":["politics","culture","all"]},
    {"name":"SVT Nyheter","url":"https://www.svt.se/nyheter/rss.xml","tags":["politics","all"]},
    {"name":"Gamereactor Sverige","url":"https://news.google.com/rss/search?q=site%3Agamereactor.se%20when%3A7d&hl=sv&gl=SE&ceid=SE%3Asv","tags":["games"]},
    {"name":"MovieZine","url":"https://news.google.com/rss/search?q=site%3Amoviezine.se%20when%3A7d&hl=sv&gl=SE&ceid=SE%3Asv","tags":["cinema"]}
  ],
  SV: [
    {"name":"Diario El Mundo","url":"https://news.google.com/rss/search?q=site%3Adiario.elmundo.sv%20when%3A7d&hl=es-419&gl=SV&ceid=SV%3Aes-419","tags":["politics","all"]},
    {"name":"El Diario de Hoy","url":"https://news.google.com/rss/search?q=site%3Aelsalvador.com%20when%3A7d&hl=es-419&gl=SV&ceid=SV%3Aes-419","tags":["politics","all"]},
    {"name":"El Faro","url":"https://news.google.com/rss/search?q=site%3Aelfaro.net%20when%3A7d&hl=es-419&gl=SV&ceid=SV%3Aes-419","tags":["politics","all"]},
    {"name":"La Prensa Gráfica","url":"https://news.google.com/rss/search?q=site%3Alaprensagrafica.com%20when%3A7d&hl=es-419&gl=SV&ceid=SV%3Aes-419","tags":["politics","all"]}
  ],
  TH: [
    {"name":"ข่าวสด","url":"https://www.khaosod.co.th/feed","tags":["politics","all"]},
    {"name":"มติชน","url":"https://news.google.com/rss/search?q=site%3Awww.matichon.co.th%20when%3A7d&hl=th&gl=TH&ceid=TH%3Ath","tags":["politics","all"]},
    {"name":"Bangkok Post","url":"https://www.bangkokpost.com/rss/data/topstories.xml","tags":["politics","all"]},
    {"name":"ไทยรัฐ","url":"https://www.thairath.co.th/rss/news","tags":["politics","all"]},
    {"name":"Blognone","url":"https://news.google.com/rss/search?q=site%3Awww.blognone.com%20when%3A7d&hl=th&gl=TH&ceid=TH%3Ath","tags":["tech"]},
    {"name":"GamingDose","url":"https://news.google.com/rss/search?q=site%3Awww.gamingdose.com%20when%3A7d&hl=th&gl=TH&ceid=TH%3Ath","tags":["games"]},
    {"name":"สยามสปอร์ต","url":"https://news.google.com/rss/search?q=site%3Awww.siamsport.co.th%20when%3A7d&hl=th&gl=TH&ceid=TH%3Ath","tags":["sports"]}
  ],
  TR: [
    {"name":"Anadolu Ajansı","url":"https://news.google.com/rss/search?q=site%3Awww.aa.com.tr%20when%3A7d&hl=tr&gl=TR&ceid=TR%3Atr","tags":["politics","all"]},
    {"name":"Sözcü","url":"https://news.google.com/rss/search?q=site%3Awww.sozcu.com.tr%20when%3A7d&hl=tr&gl=TR&ceid=TR%3Atr","tags":["politics","all"]},
    {"name":"TRT Haber","url":"https://www.trthaber.com/sondakika.rss","tags":["politics","all"]},
    {"name":"Hürriyet","url":"https://www.hurriyet.com.tr/rss/anasayfa","tags":["politics","all"]},
    {"name":"DonanımHaber","url":"https://news.google.com/rss/search?q=site%3Awww.donanimhaber.com%20when%3A7d&hl=tr&gl=TR&ceid=TR%3Atr","tags":["tech"]},
    {"name":"Fanatik","url":"https://news.google.com/rss/search?q=site%3Awww.fanatik.com.tr%20when%3A7d&hl=tr&gl=TR&ceid=TR%3Atr","tags":["sports"]},
    {"name":"Webtekno","url":"https://news.google.com/rss/search?q=site%3Awww.webtekno.com%20when%3A7d&hl=tr&gl=TR&ceid=TR%3Atr","tags":["tech"]}
  ],
  UA: [
    {"name":"Українська правда","url":"https://news.google.com/rss/search?q=site%3Awww.pravda.com.ua%20when%3A7d&hl=uk&gl=UA&ceid=UA%3Auk","tags":["politics","all"]},
    {"name":"Укрінформ","url":"https://news.google.com/rss/search?q=site%3Awww.ukrinform.ua%20when%3A7d&hl=uk&gl=UA&ceid=UA%3Auk","tags":["politics","all"]},
    {"name":"dev.ua","url":"https://news.google.com/rss/search?q=site%3Adev.ua%20when%3A7d&hl=uk&gl=UA&ceid=UA%3Auk","tags":["tech"]},
    {"name":"DOU","url":"https://news.google.com/rss/search?q=site%3Adou.ua%20when%3A7d&hl=uk&gl=UA&ceid=UA%3Auk","tags":["tech"]},
    {"name":"Спорт 24","url":"https://news.google.com/rss/search?q=site%3Asportnews.24tv.ua%20when%3A7d&hl=uk&gl=UA&ceid=UA%3Auk","tags":["sports"]},
    {"name":"Українська правда. Життя","url":"https://news.google.com/rss/search?q=site%3Alife.pravda.com.ua%20when%3A7d&hl=uk&gl=UA&ceid=UA%3Auk","tags":["culture"]}
  ],
  UY: [
    {"name":"El Observador","url":"https://news.google.com/rss/search?q=site%3Aelobservador.com.uy%20when%3A7d&hl=es-419&gl=UY&ceid=UY%3Aes-419","tags":["politics","all"]},
    {"name":"El País","url":"https://news.google.com/rss/search?q=site%3Aelpais.com.uy%20when%3A7d&hl=es-419&gl=UY&ceid=UY%3Aes-419","tags":["politics","all"]},
    {"name":"la diaria","url":"https://news.google.com/rss/search?q=site%3Aladiaria.com.uy%20when%3A7d&hl=es-419&gl=UY&ceid=UY%3Aes-419","tags":["politics","all"]},
    {"name":"Montevideo Portal","url":"https://news.google.com/rss/search?q=site%3Amontevideo.com.uy%20when%3A7d&hl=es-419&gl=UY&ceid=UY%3Aes-419","tags":["politics","all"]}
  ],
  VE: [
    {"name":"El Nacional","url":"https://news.google.com/rss/search?q=site%3Aelnacional.com%20when%3A7d&hl=es-419&gl=VE&ceid=VE%3Aes-419","tags":["politics","all"]},
    {"name":"TalCual","url":"https://news.google.com/rss/search?q=site%3Atalcualdigital.com%20when%3A7d&hl=es-419&gl=VE&ceid=VE%3Aes-419","tags":["politics","all"]},
    {"name":"Últimas Noticias","url":"https://ultimasnoticias.com.ve/feed/","tags":["politics","all"]}
  ],
  VN: [
    {"name":"Thanh Niên","url":"https://news.google.com/rss/search?q=site%3Athanhnien.vn%20when%3A7d&hl=vi&gl=VN&ceid=VN%3Avi","tags":["politics","all"]},
    {"name":"Tuổi Trẻ","url":"https://tuoitre.vn/rss/tin-moi-nhat.rss","tags":["politics","all"]},
    {"name":"VnExpress","url":"https://vnexpress.net/rss/tin-moi-nhat.rss","tags":["politics","all"]},
    {"name":"Dân Trí","url":"https://dantri.com.vn/rss/home.rss","tags":["politics","all"]},
    {"name":"GameK","url":"https://gamek.vn/home.rss","tags":["games"]},
    {"name":"GenK","url":"https://news.google.com/rss/search?q=site%3Agenk.vn%20when%3A7d&hl=vi&gl=VN&ceid=VN%3Avi","tags":["tech"]},
    {"name":"Thể Thao 247","url":"https://news.google.com/rss/search?q=site%3Athethao247.vn%20when%3A7d&hl=vi&gl=VN&ceid=VN%3Avi","tags":["sports"]}
  ],
  GB: [
    {"name":"BBC News","url":"https://feeds.bbci.co.uk/news/rss.xml","tags":["politics","all"]},
    {"name":"The Guardian","url":"https://www.theguardian.com/international/rss","tags":["politics","culture","all"]},
    {"name":"Sky News","url":"https://feeds.skynews.com/feeds/rss/home.xml","tags":["politics","all"]},
    {"name":"The Independent","url":"https://www.independent.co.uk/news/uk/rss","tags":["politics","all"]},
    {"name":"Eurogamer","url":"https://www.eurogamer.net/feed","tags":["games"]},
    {"name":"NME","url":"https://www.nme.com/feed","tags":["music","cinema"]},
    {"name":"Empire","url":"https://news.google.com/rss/search?q=site%3Aempireonline.com&hl=en-GB&gl=GB&ceid=GB%3Aen","tags":["cinema"]}
  ],
  JP: [
    {"name":"TBS NEWS DIG","url":"https://news.google.com/rss/search?q=site%3Anewsdig.tbs.co.jp%20when%3A7d&hl=ja&gl=JP&ceid=JP%3Aja","tags":["politics","all"]},
    {"name":"Impress Watch","url":"https://news.google.com/rss/search?q=site%3Awww.watch.impress.co.jp%20when%3A7d&hl=ja&gl=JP&ceid=JP%3Aja","tags":["tech"]},
    {"name":"ITmedia NEWS","url":"https://news.google.com/rss/search?q=site%3Awww.itmedia.co.jp%20when%3A7d&hl=ja&gl=JP&ceid=JP%3Aja","tags":["tech"]},
    {"name":"ORICON NEWS","url":"https://news.google.com/rss/search?q=site%3Awww.oricon.co.jp%20when%3A7d&hl=ja&gl=JP&ceid=JP%3Aja","tags":["music","cinema"]},
    {"name":"ファミ通","url":"https://news.google.com/rss/search?q=site%3Awww.famitsu.com%20when%3A7d&hl=ja&gl=JP&ceid=JP%3Aja","tags":["games"]},
    {"name":"日刊スポーツ","url":"https://news.google.com/rss/search?q=site%3Awww.nikkansports.com%20when%3A7d&hl=ja&gl=JP&ceid=JP%3Aja","tags":["sports"]},
    {"name":"NHK","url":"https://news.google.com/rss/search?q=site%3Awww3.nhk.or.jp&hl=ja-JP&gl=JP&ceid=JP%3Aja","tags":["politics","all"]},
    {"name":"The Japan Times","url":"https://www.japantimes.co.jp/feed/","tags":["politics","culture","all"]},
    {"name":"朝日新聞","url":"https://news.google.com/rss/search?q=site%3Aasahi.com%20when%3A7d&hl=ja&gl=JP&ceid=JP%3Aja","tags":["politics","all"]},
    {"name":"読売新聞","url":"https://news.google.com/rss/search?q=site%3Ayomiuri.co.jp%20when%3A7d&hl=ja&gl=JP&ceid=JP%3Aja","tags":["politics","all"]},
    {"name":"共同通信","url":"https://news.google.com/rss/search?q=site%3Akyodonews.jp%20when%3A7d&hl=ja&gl=JP&ceid=JP%3Aja","tags":["politics","all"]},
    {"name":"毎日新聞","url":"https://news.google.com/rss/search?q=site%3Amainichi.jp%20when%3A7d&hl=ja&gl=JP&ceid=JP%3Aja","tags":["politics","all"]},
    {"name":"4Gamer","url":"https://news.google.com/rss/search?q=site%3A4gamer.net&hl=ja-JP&gl=JP&ceid=JP%3Aja","tags":["games"]}
  ],
  CA: [
    {"name":"CBC News","url":"https://www.cbc.ca/cmlink/rss-topstories","tags":["politics","all"]},
    {"name":"The Globe and Mail","url":"https://news.google.com/rss/search?q=site%3Atheglobeandmail.com&hl=en-CA&gl=CA&ceid=CA%3Aen","tags":["politics","all"]},
    {"name":"CTV News","url":"https://www.ctvnews.ca/arc/outboundfeeds/rss/?outputType=xml","tags":["politics","all"]},
    {"name":"Global News","url":"https://globalnews.ca/feed/","tags":["politics","all"]}
  ],
  AU: [
    {"name":"ABC News Australia","url":"https://www.abc.net.au/news/feed/51120/rss.xml","tags":["politics","all"]},
    {"name":"The Guardian Australia","url":"https://www.theguardian.com/australia-news/rss","tags":["politics","all"]},
    {"name":"SBS News","url":"https://www.sbs.com.au/news/topic/latest/feed","tags":["politics","all"]},
    {"name":"The Conversation Australia","url":"https://theconversation.com/au/articles.atom","tags":["politics","culture","tech"]}
  ],
  RU: [
    {"name":"Медуза","url":"https://meduza.io/rss/all","tags":["politics","all"]},
    {"name":"Настоящее время","url":"https://www.currenttime.tv/api/","tags":["politics","all"]},
    {"name":"DW на русском","url":"https://rss.dw.com/rdf/rss-ru-all","tags":["politics","all"]},
    {"name":"BBC News Русская служба","url":"https://feeds.bbci.co.uk/russian/rss.xml","tags":["politics","all"]},
    {"name":"Новая газета Европа","url":"https://news.google.com/rss/search?q=site%3Anovayagazeta.eu%20when%3A7d&hl=ru&gl=RU&ceid=RU%3Aru","tags":["politics","all"]}
  ],
};
